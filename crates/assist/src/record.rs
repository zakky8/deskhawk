//! The record of a task: what was asked, what was planned, what was done.

use deskhawk_core::StepResult;
use serde::{Deserialize, Serialize};

/// One task as DeskHawk itself wrote it down. What the person is shown about
/// a task comes from here and not from the model.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct TaskRecord {
    /// The task in the person's own words.
    pub goal: String,
    /// The plan, one line each.
    pub plan: Vec<String>,
    /// The steps in the order they were started.
    pub steps: Vec<StepRecord>,
}

/// One step of a task.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct StepRecord {
    /// The id of the step (see [`crate::Step::id`]).
    pub id: u64,
    /// What the engine said. `None` while the step runs, and for good when
    /// its answer never came: it may have acted then, so it is not sent again.
    pub result: Option<StepResult>,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_new_record_is_empty_and_an_unanswered_step_stays_unanswered() {
        let mut record = TaskRecord::default();
        assert!(record.goal.is_empty() && record.plan.is_empty() && record.steps.is_empty());
        record.goal = "add a line".into();
        record.steps.push(StepRecord {
            id: 7,
            result: None,
        });
        let text = serde_json::to_string(&record).unwrap();
        assert_eq!(serde_json::from_str::<TaskRecord>(&text).unwrap(), record);
    }
}
