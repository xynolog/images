//! The progress reports that came sooner than the queue writes them (JOBS.md
//! § `job:report-progress`).

use std::collections::HashMap;
use xynolog::types::JobStoredProgress;

/// Each job whose progress was written less than an interval ago, and the
/// latest report of it since, which waits for the interval to pass.
#[derive(Default)]
pub struct Reports(HashMap<String, Option<JobStoredProgress>>);

impl Reports {
    /// A report of the job came. Answers it when it is to be written now,
    /// which begins an interval. One that comes within an interval waits, in
    /// place of any that waits already.
    pub fn came(&mut self, id: &str, progress: JobStoredProgress) -> Option<JobStoredProgress> {
        if let Some(waiting) = self.0.get_mut(id) {
            *waiting = Some(progress);
            return None;
        }
        self.0.insert(id.to_owned(), None);
        Some(progress)
    }

    /// The job's interval has passed. Answers the report that waited, which is
    /// to be written now and begins another.
    pub fn passed(&mut self, id: &str) -> Option<JobStoredProgress> {
        let waited = self.0.get_mut(id).and_then(Option::take);
        if waited.is_none() {
            self.0.remove(id);
        }
        waited
    }

    /// The job stopped running. What waits is of an attempt that is over, and
    /// is not written on the next.
    pub fn stopped(&mut self, id: &str) {
        if let Some(waiting) = self.0.get_mut(id) {
            *waiting = None;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use xynolog::types::JobProgress;

    fn at(percentage: u8) -> JobStoredProgress {
        JobStoredProgress::JobProgress(JobProgress::new(percentage.into()))
    }

    #[test]
    fn of_the_reports_within_an_interval_the_last_is_written_when_it_has_passed() {
        let mut reports = Reports::default();
        assert_eq!(reports.came("a", at(10)), Some(at(10)));
        assert_eq!(reports.came("a", at(20)), None);
        assert_eq!(reports.came("a", at(30)), None);
        assert_eq!(reports.came("b", at(5)), Some(at(5)));
        assert_eq!(reports.passed("a"), Some(at(30)));
        // Writing it began another.
        assert_eq!(reports.came("a", at(40)), None);
        assert_eq!(reports.passed("a"), Some(at(40)));
        // Nothing came within this one, so the next is written as it comes.
        assert_eq!(reports.passed("a"), None);
        assert_eq!(reports.came("a", at(50)), Some(at(50)));
    }

    #[test]
    fn a_report_that_waits_when_its_job_stops_running_is_dropped_and_its_interval_goes_on() {
        let mut reports = Reports::default();
        assert_eq!(reports.came("a", at(10)), Some(at(10)));
        assert_eq!(reports.came("a", at(90)), None);
        reports.stopped("a");
        assert_eq!(reports.came("a", at(1)), None);
        assert_eq!(reports.passed("a"), Some(at(1)));
        reports.stopped("a");
        assert_eq!(reports.passed("a"), None);
        assert!(reports.0.is_empty());
    }
}
