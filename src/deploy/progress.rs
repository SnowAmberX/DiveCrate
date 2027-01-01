use super::{Point, Stats};
use std::sync::{Arc, Mutex};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DeploymentPhase {
    Checking,
    Preparing,
    MovingOld,
    Publishing,
    Verifying,
    RollingBack,
    Finishing,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct DeploymentProgressUpdate {
    pub phase: DeploymentPhase,
    pub files: Option<(usize, usize)>,
}

/// A local host may read progress. Dropping or delaying observations never
/// delays the deployment or creates an authority to modify any files.
#[derive(Clone, Default)]
pub struct DeploymentProgress(Arc<Mutex<Option<DeploymentProgressUpdate>>>);

impl DeploymentProgress {
    pub fn snapshot(&self) -> Option<DeploymentProgressUpdate> {
        self.0.try_lock().ok().and_then(|value| *value)
    }

    pub(super) fn report(&self, stats: Option<&Stats>) -> Reporter<'_> {
        let (new_files, old_files) = stats.map_or((0, 0), |stats| {
            (stats.create + stats.replace, stats.remove + stats.replace)
        });
        let reporter = Reporter {
            sink: self,
            new_files,
            old_files,
            prepared: 0,
            moved: 0,
            published: 0,
            rolling_back: false,
        };
        reporter.emit(DeploymentPhase::Checking, None);
        reporter
    }
}

pub(super) struct Reporter<'a> {
    sink: &'a DeploymentProgress,
    new_files: usize,
    old_files: usize,
    prepared: usize,
    moved: usize,
    published: usize,
    rolling_back: bool,
}

impl Reporter<'_> {
    fn emit(&self, phase: DeploymentPhase, files: Option<(usize, usize)>) {
        if let Ok(mut value) = self.sink.0.try_lock() {
            *value = Some(DeploymentProgressUpdate { phase, files });
        }
    }

    pub(super) fn update(&mut self, point: Point) {
        use DeploymentPhase as Phase;
        match point {
            Point::Prepared if self.new_files > 0 => {
                self.emit(Phase::Preparing, Some((0, self.new_files)))
            }
            Point::Staged => {
                self.prepared += 1;
                self.emit(Phase::Preparing, Some((self.prepared, self.new_files)));
            }
            Point::BeforeBackup => self.emit(Phase::MovingOld, Some((self.moved, self.old_files))),
            Point::AfterBackup => {
                self.moved += 1;
                self.emit(Phase::MovingOld, Some((self.moved, self.old_files)));
            }
            Point::BeforePublish => {
                self.emit(Phase::Publishing, Some((self.published, self.new_files)))
            }
            Point::AfterPublish => {
                self.published += 1;
                self.emit(Phase::Publishing, Some((self.published, self.new_files)));
            }
            Point::BeforeVerify | Point::BeforeCommit => self.emit(Phase::Verifying, None),
            Point::Rollback => {
                self.rolling_back = true;
                self.emit(Phase::RollingBack, None);
            }
            Point::AfterCommit | Point::Cleanup if !self.rolling_back => {
                self.emit(Phase::Finishing, None)
            }
            _ => {}
        }
    }
}

impl Drop for Reporter<'_> {
    fn drop(&mut self) {
        // No filesystem operation is in progress when this scope is left.
        if let Ok(mut value) = self.sink.0.lock() {
            *value = None;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dropped_or_contending_observers_do_not_lose_counts_or_leave_stale_progress() {
        let progress = DeploymentProgress::default();
        let observer = progress.clone();
        let mut publisher = progress.report(Some(&Stats {
            create: 2,
            ..Stats::default()
        }));
        let locked = observer.0.lock().unwrap();
        publisher.update(Point::Staged);
        drop(locked);
        publisher.update(Point::Staged);
        assert_eq!(observer.snapshot().unwrap().files, Some((2, 2)));
        drop(observer);
        publisher.update(Point::BeforeVerify);
        assert_eq!(
            progress.snapshot().unwrap().phase,
            DeploymentPhase::Verifying
        );
        drop(publisher);
        assert!(progress.snapshot().is_none());
        let next = progress.report(None);
        assert_eq!(
            progress.snapshot().unwrap().phase,
            DeploymentPhase::Checking
        );
        drop(next);
        assert!(progress.snapshot().is_none());
    }
}
