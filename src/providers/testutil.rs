//! A tiny in-process HTTP server so provider tests never touch the network.

use std::sync::{Arc, Mutex};

use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};

#[derive(Debug, Clone)]
pub struct Recorded {
    pub method: String,
    pub path: String,
    headers: Vec<(String, String)>,
    pub body: String,
}

impl Recorded {
    /// Case-insensitive header lookup.
    pub fn header(&self, name: &str) -> Option<&str> {
        self.headers
            .iter()
            .find(|(key, _)| key.eq_ignore_ascii_case(name))
            .map(|(_, value)| value.as_str())
    }
}

/// Answers every request with the same canned JSON reply and records them.
pub struct MockServer {
    address: std::net::SocketAddr,
    seen: Arc<Mutex<Vec<Recorded>>>,
}

impl MockServer {
    pub async fn json(status: u16, body: &str) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
        let address = listener.local_addr().expect("addr");
        let seen = Arc::new(Mutex::new(Vec::new()));

        let reply = format!(
            "HTTP/1.1 {status} Mock\r\nContent-Type: application/json\r\n\
             Content-Length: {}\r\nConnection: close\r\n\r\n{body}",
            body.len()
        );
        let log = Arc::clone(&seen);
        tokio::spawn(async move {
            while let Ok((stream, _)) = listener.accept().await {
                let reply = reply.clone();
                let log = Arc::clone(&log);
                tokio::spawn(async move {
                    if let Some(request) = read_request(stream, &reply).await {
                        log.lock().unwrap().push(request);
                    }
                });
            }
        });

        Self { address, seen }
    }

    pub fn url(&self) -> String {
        format!("http://{}", self.address)
    }

    pub fn requests(&self) -> Vec<Recorded> {
        self.seen.lock().unwrap().clone()
    }
}

async fn read_request(mut stream: TcpStream, reply: &str) -> Option<Recorded> {
    let mut buffer = Vec::new();
    let mut chunk = [0u8; 4096];
    let header_end = loop {
        let read = stream.read(&mut chunk).await.ok()?;
        if read == 0 {
            return None;
        }
        buffer.extend_from_slice(&chunk[..read]);
        if let Some(position) = find(&buffer, b"\r\n\r\n") {
            break position + 4;
        }
    };

    let head = String::from_utf8_lossy(&buffer[..header_end]).into_owned();
    let mut lines = head.lines();
    let mut request_line = lines.next()?.split_whitespace();
    let method = request_line.next()?.to_owned();
    let path = request_line.next()?.to_owned();
    let headers: Vec<(String, String)> = lines
        .filter_map(|line| line.split_once(':'))
        .map(|(key, value)| (key.trim().to_owned(), value.trim().to_owned()))
        .collect();

    let length = headers
        .iter()
        .find(|(key, _)| key.eq_ignore_ascii_case("content-length"))
        .and_then(|(_, value)| value.parse::<usize>().ok())
        .unwrap_or(0);
    while buffer.len() < header_end + length {
        let read = stream.read(&mut chunk).await.ok()?;
        if read == 0 {
            break;
        }
        buffer.extend_from_slice(&chunk[..read]);
    }

    stream.write_all(reply.as_bytes()).await.ok()?;
    let _ = stream.shutdown().await;

    Some(Recorded {
        method,
        path,
        headers,
        body: String::from_utf8_lossy(&buffer[header_end..]).into_owned(),
    })
}

fn find(haystack: &[u8], needle: &[u8]) -> Option<usize> {
    haystack
        .windows(needle.len())
        .position(|window| window == needle)
}

// --- In-memory provider ------------------------------------------------------

use std::collections::VecDeque;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

use async_trait::async_trait;

use super::{Completion, CompletionRequest, Provider, ProviderError, Usage};
use crate::config::ProviderId;

/// A provider that never leaves the process. It records every request, tracks
/// how many ran at once, and answers from a script (or echoes when empty).
#[derive(Debug)]
pub struct FakeProvider {
    id: ProviderId,
    mutates_workspace: bool,
    delay: Duration,
    running: AtomicUsize,
    peak: AtomicUsize,
    calls: Mutex<Vec<CompletionRequest>>,
    script: Mutex<VecDeque<Result<String, String>>>,
    /// When set, every request fails with this HTTP status.
    http_status: Option<u16>,
}

impl FakeProvider {
    pub fn new(id: ProviderId) -> Self {
        Self {
            id,
            mutates_workspace: false,
            delay: Duration::ZERO,
            running: AtomicUsize::new(0),
            peak: AtomicUsize::new(0),
            calls: Mutex::new(Vec::new()),
            script: Mutex::new(VecDeque::new()),
            http_status: None,
        }
    }

    /// Every request fails the way an API does: `429`, `503`, `401`...
    pub fn failing_with_http(mut self, status: u16) -> Self {
        self.http_status = Some(status);
        self
    }

    pub fn delayed(mut self, delay: Duration) -> Self {
        self.delay = delay;
        self
    }

    pub fn mutating(mut self) -> Self {
        self.mutates_workspace = true;
        self
    }

    /// Replies used in order; after they run out, requests are echoed.
    pub fn replying(self, replies: &[&str]) -> Self {
        *self.script.lock().unwrap() = replies.iter().map(|r| Ok((*r).to_owned())).collect();
        self
    }

    /// Like [`Self::replying`], but each item may be an error message.
    pub fn scripted(self, script: Vec<Result<&str, &str>>) -> Self {
        *self.script.lock().unwrap() = script
            .into_iter()
            .map(|item| item.map(str::to_owned).map_err(str::to_owned))
            .collect();
        self
    }

    pub fn shared(self) -> Arc<Self> {
        Arc::new(self)
    }

    /// Highest number of requests that were in flight at the same time.
    pub fn peak_concurrency(&self) -> usize {
        self.peak.load(Ordering::SeqCst)
    }

    pub fn calls(&self) -> Vec<CompletionRequest> {
        self.calls.lock().unwrap().clone()
    }
}

#[async_trait]
impl Provider for FakeProvider {
    fn id(&self) -> ProviderId {
        self.id
    }

    fn mutates_workspace(&self) -> bool {
        self.mutates_workspace
    }

    async fn complete(&self, request: &CompletionRequest) -> Result<Completion, ProviderError> {
        self.calls.lock().unwrap().push(request.clone());
        let now = self.running.fetch_add(1, Ordering::SeqCst) + 1;
        self.peak.fetch_max(now, Ordering::SeqCst);
        if !self.delay.is_zero() {
            tokio::time::sleep(self.delay).await;
        }
        self.running.fetch_sub(1, Ordering::SeqCst);

        if let Some(status) = self.http_status {
            return Err(ProviderError::Api {
                provider: self.id,
                status,
                body: format!("simulated HTTP {status}"),
            });
        }

        let scripted = self.script.lock().unwrap().pop_front();
        match scripted {
            Some(Err(detail)) => Err(ProviderError::BadResponse {
                provider: self.id,
                detail,
            }),
            Some(Ok(text)) => Ok(answer(text, request)),
            None => {
                let prompt = request.messages.last().map_or("", |m| m.content.as_str());
                Ok(answer(
                    format!("{}:{}:{prompt}", self.id, request.model),
                    request,
                ))
            }
        }
    }
}

fn answer(text: String, request: &CompletionRequest) -> Completion {
    Completion {
        text,
        usage: Usage {
            input_tokens: 10,
            output_tokens: 5,
            cost_micro_usd: 0,
        },
        model: request.model.clone(),
    }
}
