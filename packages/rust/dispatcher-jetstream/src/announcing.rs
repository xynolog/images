//! What this dispatcher has yet to announce of each job, and what it has
//! (JOBS.md § `job:announce`).

use std::collections::{HashMap, VecDeque};

/// The last revision of a job known to have been written, and whether it, or
/// a later one, has been announced.
struct Known {
    revision: u64,
    is_said: bool,
}

/// The jobs to announce, in turn, and what is known of each this dispatcher
/// has announced or is to. No job is in it, only its id: a job is read when
/// it is announced, so what is said of it is how it stands by then.
#[derive(Default)]
pub struct Announcing {
    /// The next first, and each once.
    turns: VecDeque<String>,
    known: HashMap<String, Known>,
}

impl Announcing {
    /// A change of the job is written, as its `revision`.
    pub fn changed(&mut self, id: &str, revision: u64) {
        let known = self.known.entry(id.to_owned()).or_insert(Known {
            revision,
            is_said: false,
        });
        known.revision = known.revision.max(revision);
        known.is_said = false;
        if !self.turns.iter().any(|turn| turn == id) {
            self.turns.push_back(id.to_owned());
        }
    }

    /// The job is delivered as it stands at `revision`, and is announced
    /// unless it has been so already or is to be.
    pub fn delivered(&mut self, id: &str, revision: u64) {
        if self
            .known
            .get(id)
            .is_none_or(|known| known.revision < revision)
        {
            self.changed(id, revision);
        }
    }

    /// The lease of the job is looked at, which stands at `revision` and
    /// `has_ended` or not: one whose last announcement was not taken gets its
    /// turn again. Answers whether the lease can be settled, which it can
    /// once the job's end is announced. Past what was announced, an open job
    /// has only checkpointed, and nobody is told of that.
    pub fn looked_at(&mut self, id: &str, revision: u64, has_ended: bool) -> bool {
        let is_said = self
            .known
            .get(id)
            .is_some_and(|known| known.is_said && (known.revision >= revision || !has_ended));
        if !is_said {
            self.changed(id, revision);
        }
        has_ended && is_said
    }

    /// The job whose turn it is.
    pub fn next(&mut self) -> Option<String> {
        self.turns.pop_front()
    }

    /// The job was announced as it stood at `revision`. A later change of it
    /// is still to be.
    pub fn said(&mut self, id: &str, revision: u64) {
        if let Some(known) = self.known.get_mut(id)
            && known.revision <= revision
        {
            *known = Known {
                revision,
                is_said: true,
            };
        }
    }

    /// The queue let go of the job: nothing more is said of it.
    pub fn forget(&mut self, id: &str) {
        self.turns.retain(|turn| turn != id);
        self.known.remove(id);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn turns(announcing: &mut Announcing) -> Vec<String> {
        std::iter::from_fn(|| announcing.next()).collect()
    }

    #[test]
    fn a_job_that_changes_twice_before_its_turn_has_one_and_keeps_its_place() {
        let mut announcing = Announcing::default();
        announcing.changed("a", 1);
        announcing.changed("b", 1);
        announcing.changed("a", 2);
        assert_eq!(turns(&mut announcing), ["a", "b"]);
    }

    #[test]
    fn a_delivered_job_is_announced_unless_it_has_been_as_it_stands_or_is_to_be() {
        let mut announcing = Announcing::default();
        // One this dispatcher knows nothing of, as after a restart.
        announcing.delivered("a", 3);
        assert_eq!(turns(&mut announcing), ["a"]);
        // It is being announced.
        announcing.delivered("a", 3);
        assert_eq!(turns(&mut announcing), [] as [&str; 0]);
        announcing.said("a", 3);
        announcing.delivered("a", 3);
        assert_eq!(turns(&mut announcing), [] as [&str; 0]);
        // It checkpointed, and its lease ran out.
        announcing.delivered("a", 4);
        assert_eq!(turns(&mut announcing), ["a"]);
    }

    #[test]
    fn a_change_made_while_the_one_before_is_announced_is_still_to_be() {
        let mut announcing = Announcing::default();
        announcing.changed("a", 1);
        assert_eq!(announcing.next().as_deref(), Some("a"));
        announcing.changed("a", 2);
        announcing.said("a", 1);
        assert!(!announcing.looked_at("a", 2, true));
        assert_eq!(turns(&mut announcing), ["a"]);
        announcing.said("a", 2);
        assert!(announcing.looked_at("a", 2, true));
        assert_eq!(turns(&mut announcing), [] as [&str; 0]);
    }

    #[test]
    fn what_was_not_taken_gets_its_turn_when_its_lease_is_looked_at() {
        let mut announcing = Announcing::default();
        announcing.changed("a", 2);
        assert_eq!(turns(&mut announcing), ["a"]);
        for _ in 0..2 {
            assert!(!announcing.looked_at("a", 2, false));
            assert_eq!(turns(&mut announcing), ["a"]);
        }
    }

    /// An open job's checkpoint is not announced, however often its lease is
    /// looked at. An end always is, and its lease is held until then.
    #[test]
    fn a_lease_is_settled_once_the_end_is_announced_and_a_checkpoint_never_is() {
        let mut announcing = Announcing::default();
        announcing.changed("a", 2);
        assert_eq!(turns(&mut announcing), ["a"]);
        announcing.said("a", 2);
        assert!(!announcing.looked_at("a", 3, false));
        assert_eq!(turns(&mut announcing), [] as [&str; 0]);

        assert!(!announcing.looked_at("a", 4, true));
        assert_eq!(turns(&mut announcing), ["a"]);
        announcing.said("a", 4);
        assert!(announcing.looked_at("a", 4, true));
    }

    #[test]
    fn a_job_let_go_of_has_no_turn_left() {
        let mut announcing = Announcing::default();
        announcing.changed("a", 2);
        announcing.changed("b", 1);
        announcing.forget("a");
        // What was being said of it as it went.
        announcing.said("a", 2);
        assert_eq!(turns(&mut announcing), ["b"]);
        assert!(announcing.known.contains_key("b") && announcing.known.len() == 1);
    }
}
