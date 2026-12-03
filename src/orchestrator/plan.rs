//! The plan Claude writes and the verdict it gives, plus the (forgiving)
//! JSON parsing and the (strict) validation around them.

use std::collections::{BTreeMap, BTreeSet};

use serde::Deserialize;
use serde::de::DeserializeOwned;

use crate::config::Role;

/// More than this and the plan is rejected: it is a sign of a runaway split.
pub const MAX_TASKS: usize = 12;

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct Task {
    pub id: String,
    pub role: Role,
    pub instruction: String,
    #[serde(default)]
    pub depends_on: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Default, Deserialize)]
pub struct Plan {
    #[serde(default)]
    pub summary: String,
    /// Used when the request needs no delegation.
    #[serde(default)]
    pub direct_answer: Option<String>,
    #[serde(default)]
    pub tasks: Vec<Task>,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct Verdict {
    pub approved: bool,
    #[serde(default)]
    pub feedback: String,
    /// Ids of tasks to redo when `approved` is false.
    #[serde(default)]
    pub redo: Vec<String>,
    /// The final reply for the user.
    #[serde(default)]
    pub answer: String,
}

impl Plan {
    /// Rejects plans the executor could not run safely.
    pub fn validate(&self) -> Result<(), String> {
        if self.tasks.is_empty() {
            let has_answer = self
                .direct_answer
                .as_deref()
                .is_some_and(|answer| !answer.trim().is_empty());
            return if has_answer {
                Ok(())
            } else {
                Err("the plan has no tasks and no direct_answer".to_owned())
            };
        }
        if self.tasks.len() > MAX_TASKS {
            return Err(format!(
                "the plan has {} tasks; the maximum is {MAX_TASKS}",
                self.tasks.len()
            ));
        }

        let mut ids = BTreeSet::new();
        for task in &self.tasks {
            if task.id.trim().is_empty() {
                return Err("a task has an empty id".to_owned());
            }
            if task.instruction.trim().is_empty() {
                return Err(format!("task `{}` has an empty instruction", task.id));
            }
            if !ids.insert(task.id.as_str()) {
                return Err(format!("the task id `{}` is used twice", task.id));
            }
        }
        for task in &self.tasks {
            for dependency in &task.depends_on {
                if dependency == &task.id {
                    return Err(format!("task `{}` depends on itself", task.id));
                }
                if !ids.contains(dependency.as_str()) {
                    return Err(format!(
                        "task `{}` depends on `{dependency}`, which does not exist",
                        task.id
                    ));
                }
            }
        }
        self.reject_cycles()
    }

    /// Kahn's algorithm: whatever cannot be ordered is part of a cycle.
    fn reject_cycles(&self) -> Result<(), String> {
        let mut waiting: BTreeMap<&str, usize> = self
            .tasks
            .iter()
            .map(|task| (task.id.as_str(), task.depends_on.len()))
            .collect();
        let mut ready: Vec<&str> = waiting
            .iter()
            .filter(|&(_, &count)| count == 0)
            .map(|(&id, _)| id)
            .collect();
        let mut ordered = 0;
        while let Some(id) = ready.pop() {
            ordered += 1;
            for task in self
                .tasks
                .iter()
                .filter(|t| t.depends_on.iter().any(|d| d == id))
            {
                let count = waiting.get_mut(task.id.as_str()).expect("known id");
                *count -= 1;
                if *count == 0 {
                    ready.push(task.id.as_str());
                }
            }
        }
        if ordered == self.tasks.len() {
            Ok(())
        } else {
            let stuck: Vec<_> = waiting
                .iter()
                .filter(|&(_, &count)| count > 0)
                .map(|(&id, _)| id)
                .collect();
            Err(format!(
                "the task dependencies form a cycle (involving: {})",
                stuck.join(", ")
            ))
        }
    }

    /// `seeds` that exist in the plan, plus everything that depends on them,
    /// directly or not: if a task is redone, its consumers must be too.
    pub fn with_dependents(&self, seeds: &[String]) -> BTreeSet<String> {
        let mut redo: BTreeSet<String> = self
            .tasks
            .iter()
            .filter(|task| seeds.contains(&task.id))
            .map(|task| task.id.clone())
            .collect();
        loop {
            let before = redo.len();
            for task in &self.tasks {
                if task.depends_on.iter().any(|d| redo.contains(d)) {
                    redo.insert(task.id.clone());
                }
            }
            if redo.len() == before {
                return redo;
            }
        }
    }
}

/// Reads the first JSON value that parses as `T`, ignoring prose, code fences
/// and trailing text around it. Models rarely return *only* JSON.
pub fn parse_json<T: DeserializeOwned>(text: &str) -> Result<T, String> {
    // Bounded: a reply full of braces must not make this quadratic.
    const MAX_STARTS: usize = 32;

    let mut syntax_error = None;
    for (start, _) in text.match_indices('{').take(MAX_STARTS) {
        let mut values = serde_json::Deserializer::from_str(&text[start..]).into_iter::<T>();
        match values.next() {
            Some(Ok(value)) => return Ok(value),
            // Valid JSON of the wrong shape (an unknown role, a missing
            // field): this *is* the object the model meant. Do not look
            // further, or a lenient inner object could be mistaken for it.
            Some(Err(error)) if error.classify() != serde_json::error::Category::Syntax => {
                return Err(error.to_string());
            }
            // Not JSON at all (prose such as "{this}"): try the next brace.
            Some(Err(error)) => {
                syntax_error.get_or_insert_with(|| error.to_string());
            }
            None => {}
        }
    }
    Err(syntax_error.unwrap_or_else(|| "no JSON object found in the reply".to_owned()))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn task(id: &str, deps: &[&str]) -> Task {
        Task {
            id: id.to_owned(),
            role: Role::Coder,
            instruction: format!("do {id}"),
            depends_on: deps.iter().map(|d| (*d).to_owned()).collect(),
        }
    }

    fn plan(tasks: Vec<Task>) -> Plan {
        Plan {
            tasks,
            ..Plan::default()
        }
    }

    #[test]
    fn a_valid_dag_passes() {
        let plan = plan(vec![
            task("a", &[]),
            task("b", &["a"]),
            task("c", &["a", "b"]),
        ]);
        assert_eq!(plan.validate(), Ok(()));
    }

    #[test]
    fn no_tasks_needs_a_direct_answer() {
        assert!(Plan::default().validate().is_err());
        let answered = Plan {
            direct_answer: Some("42".into()),
            ..Plan::default()
        };
        assert_eq!(answered.validate(), Ok(()));
    }

    #[test]
    fn duplicate_ids_unknown_and_self_dependencies_are_rejected() {
        let duplicate = plan(vec![task("a", &[]), task("a", &[])]);
        assert!(duplicate.validate().unwrap_err().contains("twice"));

        let unknown = plan(vec![task("a", &["ghost"])]);
        assert!(unknown.validate().unwrap_err().contains("ghost"));

        let own = plan(vec![task("a", &["a"])]);
        assert!(own.validate().unwrap_err().contains("itself"));
    }

    #[test]
    fn cycles_are_rejected_and_named() {
        let cyclic = plan(vec![
            task("a", &["c"]),
            task("b", &["a"]),
            task("c", &["b"]),
        ]);
        let error = cyclic.validate().unwrap_err();
        assert!(error.contains("cycle"), "{error}");
        assert!(error.contains('a') && error.contains('b') && error.contains('c'));
    }

    #[test]
    fn too_many_tasks_are_rejected() {
        let many = plan(
            (0..=MAX_TASKS)
                .map(|n| task(&format!("t{n}"), &[]))
                .collect(),
        );
        assert!(many.validate().unwrap_err().contains("maximum"));
    }

    #[test]
    fn blank_instructions_are_rejected() {
        let mut blank = task("a", &[]);
        blank.instruction = "  ".into();
        assert!(plan(vec![blank]).validate().is_err());
    }

    #[test]
    fn redoing_a_task_redoes_everything_downstream() {
        let plan = plan(vec![
            task("a", &[]),
            task("b", &["a"]),
            task("c", &["b"]),
            task("d", &[]),
        ]);
        let redo = plan.with_dependents(&["a".to_owned(), "ghost".to_owned()]);
        assert_eq!(redo, BTreeSet::from(["a".into(), "b".into(), "c".into()]));
    }

    #[test]
    fn json_is_found_inside_fences_prose_and_trailing_text() {
        let reply = "Sure! Here is the plan {not json} first:\n```json\n\
            {\"summary\":\"s\",\"tasks\":[{\"id\":\"a\",\"role\":\"coder\",\"instruction\":\"x\"}]}\n\
            ```\nHope that helps {really}.";
        let plan: Plan = parse_json(reply).unwrap();
        assert_eq!(plan.summary, "s");
        assert_eq!(plan.tasks[0].role, Role::Coder);
    }

    #[test]
    fn unknown_roles_and_missing_json_give_readable_errors() {
        let unknown = r#"{"tasks":[{"id":"a","role":"wizard","instruction":"x"}]}"#;
        let error = parse_json::<Plan>(unknown).unwrap_err();
        assert!(error.contains("wizard"), "{error}");

        let none = parse_json::<Plan>("I cannot do that.").unwrap_err();
        assert!(none.contains("no JSON"));
    }

    #[test]
    fn a_verdict_needs_the_approved_flag() {
        assert!(parse_json::<Verdict>(r#"{"feedback":"hmm"}"#).is_err());
        let verdict: Verdict = parse_json(r#"{"approved":false,"redo":["a"]}"#).unwrap();
        assert!(!verdict.approved);
        assert_eq!(verdict.redo, ["a"]);
    }
}
