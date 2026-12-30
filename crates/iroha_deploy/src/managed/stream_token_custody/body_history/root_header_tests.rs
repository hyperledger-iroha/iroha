//! Genuine parser root reads preserve canonical bytes, decoder limits and native exit refusal.

use super::*;
use crate::managed::stream_token_custody::renewal_tests::Fixture;
use std::{cell::RefCell, ffi::OsString};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Point {
    Inventory,
    Original,
    Anchor,
}
#[derive(Default, Debug, PartialEq, Eq)]
struct Counts {
    separate: usize,
    grouped: usize,
    order: Vec<Point>,
}
type Hook = Box<dyn FnMut(Point) -> Result<()>>;
struct State {
    original: bool,
    root: Arc<PrivateDirectory>,
    counts: Counts,
    hook: Option<Hook>,
}
thread_local! {
    static STATE: RefCell<Option<State>> = const { RefCell::new(None) };
}
pub(super) fn original_recipe() -> bool {
    STATE.with(|state| state.borrow().as_ref().is_some_and(|state| state.original))
}
pub(super) fn begin(grouped: bool) {
    STATE.with(|state| {
        if let Some(state) = state.borrow_mut().as_mut() {
            if grouped {
                state.counts.grouped += 1;
            } else {
                state.counts.separate += 1;
            }
        }
    });
}
pub(super) fn hit(root: &Arc<PrivateDirectory>, point: Point) -> Result<()> {
    let (selected, mut hook) = STATE.with(|state| {
        let mut state = state.borrow_mut();
        match state.as_mut() {
            Some(state) if Arc::ptr_eq(root, &state.root) => {
                state.counts.order.push(point);
                (true, state.hook.take())
            }
            _ => (false, None),
        }
    });
    let result = hook.as_mut().map_or(Ok(()), |hook| hook(point));
    if selected {
        STATE.with(|state| state.borrow_mut().as_mut().unwrap().hook = hook);
    }
    result
}
fn observe<T>(
    original: bool,
    root: &Arc<PrivateDirectory>,
    hook: Option<Hook>,
    action: impl FnOnce() -> T,
) -> (T, Counts) {
    struct Restore(Option<State>);
    impl Drop for Restore {
        fn drop(&mut self) {
            STATE.with(|state| state.replace(self.0.take()));
        }
    }
    let _restore = Restore(STATE.with(|state| {
        state.replace(Some(State {
            original,
            root: Arc::clone(root),
            counts: Counts::default(),
            hook,
        }))
    }));
    let result = action();
    let counts = STATE.with(|state| state.take().unwrap().counts);
    (result, counts)
}
fn header(fixture: &Fixture, history: &BodyHistory) -> Result<RootHeader> {
    let plan = fixture.owner.authority.provider_plan()?;
    read_root_header(&fixture.owner, history.purpose, &history.root, &plan)
}
#[derive(Debug, PartialEq, Eq)]
struct Summary {
    outer: [u8; 32],
    anchor: [u8; 32],
    names: Vec<OsString>,
    records: Vec<(String, usize, Option<(usize, [u8; 32])>)>,
}
fn summary(root: &Arc<PrivateDirectory>, header: RootHeader) -> Summary {
    assert!(Arc::ptr_eq(root, &header.names.directory));
    assert!(Arc::ptr_eq(root, &header.selection_snapshot.directory));
    assert!(Arc::ptr_eq(root, &header.anchor_snapshot.directory));
    assert_eq!(header.selection.digest().unwrap(), header.outer);
    Summary {
        outer: header.outer,
        anchor: *Hash::new(encode(&header.anchor, MAX_BODY_BYTES).unwrap()).as_ref(),
        names: header.names.names,
        records: [header.selection_snapshot, header.anchor_snapshot]
            .into_iter()
            .map(|record| (record.name, record.maximum, record.observed))
            .collect(),
    }
}
fn outcome(fixture: &Fixture, history: &BodyHistory) -> std::result::Result<Summary, String> {
    header(fixture, history)
        .map(|value| summary(&history.root, value))
        .map_err(|error| error.to_string())
}
fn limits(allocation: usize) -> norito::DecodeLimits {
    norito::DecodeLimits::new(usize::MAX, usize::MAX, usize::MAX, allocation, 64)
}

struct RestoreFile {
    directory: Arc<PrivateDirectory>,
    name: &'static str,
    original: zeroize::Zeroizing<Vec<u8>>,
}
impl RestoreFile {
    fn retain(directory: &Arc<PrivateDirectory>, name: &'static str, maximum: usize) -> Self {
        Self {
            directory: Arc::clone(directory),
            name,
            original: directory.read(name, maximum).unwrap(),
        }
    }
    fn write(&self, bytes: &[u8]) {
        self.directory
            .write_atomic(self.name, bytes, PublishMode::Replace)
            .unwrap();
    }
}
impl Drop for RestoreFile {
    fn drop(&mut self) {
        self.directory
            .write_atomic(self.name, &self.original, PublishMode::Replace)
            .unwrap();
    }
}

#[test]
fn root_header_preserves_leaf_order_values_snapshots_and_active_decode_recipe() {
    let _resources = crate::managed::native_test_guard();
    let (fixture, history) = shared_snapshot_tests::history_with_bodies(2);
    let old = observe(true, &history.root, None, || outcome(&fixture, &history));
    let new = observe(false, &history.root, None, || outcome(&fixture, &history));
    assert!(old.0.is_ok());
    assert_eq!(old.0, new.0);
    assert_eq!(old.1.order, new.1.order);
    assert_eq!(
        new.1.order,
        [Point::Inventory, Point::Original, Point::Anchor]
    );
    assert_eq!((old.1.separate, old.1.grouped), (1, 0));
    assert_eq!((new.1.separate, new.1.grouped), (0, 1));
    // One existing root scope replaces three independent root producer brackets. These
    // counts identify the executed recipes, not measured syscalls or latency savings.
    let run = |original, allocation| {
        norito::core::with_decode_limits_measured(limits(allocation), || {
            observe(original, &history.root, None, || {
                outcome(&fixture, &history)
            })
        })
    };
    let old = run(true, usize::MAX);
    let new = run(false, usize::MAX);
    assert_eq!(old, new);
    assert!(old.0.0.is_ok());
    assert_eq!(new.0.1.grouped, 0);
    let exact = old.1.total_allocated_bytes();
    assert!(exact > 1);
    for allocation in [1, exact / 2, exact - 1, exact] {
        let old = run(true, allocation);
        let new = run(false, allocation);
        assert_eq!(old, new);
        assert_eq!(new.0.1.grouped, 0);
        if allocation == 1 {
            assert!(new.0.0.is_err());
        }
        if allocation == exact {
            assert!(new.0.0.is_ok());
        }
    }
}

#[test]
fn root_header_keeps_inventory_selection_and_anchor_error_order() {
    let _resources = crate::managed::native_test_guard();
    let (fixture, history) = shared_snapshot_tests::history_with_bodies(2);
    let original = RestoreFile::retain(&history.root, "original.nrt", MAX_SELECTION_BYTES);
    let anchor = RestoreFile::retain(&history.root, "anchor.nrt", MAX_BODY_BYTES);
    let compare = |expected: &[Point]| {
        let old = observe(true, &history.root, None, || outcome(&fixture, &history));
        let new = observe(false, &history.root, None, || outcome(&fixture, &history));
        assert_eq!(old.0, new.0);
        assert!(new.0.is_err());
        assert_eq!(old.1.order, expected);
        assert_eq!(new.1.order, expected);
        new.0.unwrap_err()
    };
    original.write(b"invalid original");
    anchor.write(b"invalid anchor");
    history
        .root
        .write_atomic("unexpected.nrt", b"unexpected", PublishMode::CreateNew)
        .unwrap();
    let error = compare(&[]);
    std::fs::remove_file(history.root.path().join("unexpected.nrt")).unwrap();
    assert!(
        !error.contains("invalid canonical enrollment body record"),
        "inventory bound or name refusal must precede record decoding"
    );
    assert!(compare(&[Point::Inventory]).contains("invalid canonical enrollment body record"));
    let mut selection: Selection = decode(&original.original, MAX_SELECTION_BYTES).unwrap();
    selection.profile[0] ^= 1;
    original.write(&encode(&selection, MAX_SELECTION_BYTES).unwrap());
    assert!(compare(&[Point::Inventory]).contains("original profile or purpose"));
    original.write(&original.original);
    assert!(
        compare(&[Point::Inventory, Point::Original])
            .contains("invalid canonical enrollment body record")
    );
    anchor.write(&anchor.original);
    for point in [Point::Inventory, Point::Original, Point::Anchor] {
        for original_recipe in [true, false] {
            let hook = Box::new(move |observed| {
                if observed == point {
                    Err(invalid("ordinary header inspection refused"))
                } else {
                    Ok(())
                }
            });
            let (result, _) = observe(original_recipe, &history.root, Some(hook), || {
                outcome(&fixture, &history)
            });
            assert!(
                result
                    .unwrap_err()
                    .contains("ordinary header inspection refused")
            );
        }
    }
}

#[test]
fn root_header_consumed_byte_snapshots_and_later_parser_checks_reject_replacements() {
    let _resources = crate::managed::native_test_guard();
    let (fixture, history) = shared_snapshot_tests::history_with_bodies(2);
    for (point, name, maximum) in [
        (Point::Original, "original.nrt", MAX_SELECTION_BYTES),
        (Point::Anchor, "anchor.nrt", MAX_BODY_BYTES),
    ] {
        for original_recipe in [true, false] {
            let restore = RestoreFile::retain(&history.root, name, maximum);
            let directory = Arc::clone(&history.root);
            let hook = Box::new(move |observed| {
                if observed == point {
                    directory.write_atomic(
                        name,
                        b"replacement after decode",
                        PublishMode::Replace,
                    )?;
                }
                Ok(())
            });
            let (result, _) = observe(original_recipe, &history.root, Some(hook), || {
                header(&fixture, &history)
            });
            let result = result.unwrap();
            let snapshot = if point == Point::Original {
                result.selection_snapshot
            } else {
                result.anchor_snapshot
            };
            assert!(
                snapshot.revalidate().is_err(),
                "snapshot must bind consumed original bytes"
            );
            drop(restore);
            let restore = RestoreFile::retain(&history.root, name, maximum);
            let directory = Arc::clone(&history.root);
            let hook = Box::new(move |observed| {
                if observed == point {
                    directory.write_atomic(
                        name,
                        b"replacement during parser",
                        PublishMode::Replace,
                    )?;
                }
                Ok(())
            });
            let (result, _) = observe(original_recipe, &history.root, Some(hook), || {
                history.read_current(&fixture.owner)
            });
            assert!(
                result.is_err(),
                "the full parser must close its original snapshots"
            );
            drop(restore);
            history.read_current(&fixture.owner).unwrap();
        }
    }
}

#[cfg(unix)]
#[test]
fn root_header_scope_closes_native_custody_before_returning_ordinary_errors() {
    use std::os::unix::fs::PermissionsExt as _;
    let _resources = crate::managed::native_test_guard();
    let (fixture, history) = shared_snapshot_tests::history_with_bodies(2);
    for point in [Point::Inventory, Point::Original, Point::Anchor] {
        let path = history.root.path().to_owned();
        let changed = path.clone();
        let hook = Box::new(move |observed| {
            if observed == point {
                std::fs::set_permissions(&changed, std::fs::Permissions::from_mode(0o755))?;
                return Err(invalid("ordinary header inspection refused"));
            }
            Ok(())
        });
        let (result, _) = observe(false, &history.root, Some(hook), || {
            header(&fixture, &history)
        });
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o700)).unwrap();
        assert!(matches!(result, Err(crate::managed::Error::Io(error))
            if error.kind() == std::io::ErrorKind::PermissionDenied));
        header(&fixture, &history).unwrap();
    }
    // Replacement of the exact named root must override a simultaneous semantic error.
    let path = history.root.path().to_owned();
    let displaced = fixture.temporary.path().join("displaced-header-root");
    let changed = path.clone();
    let moved = displaced.clone();
    let hook = Box::new(move |observed| {
        if observed == Point::Anchor {
            std::fs::rename(&changed, &moved)?;
            std::fs::create_dir(&changed)?;
            std::fs::set_permissions(&changed, std::fs::Permissions::from_mode(0o700))?;
            return Err(invalid("ordinary header inspection refused"));
        }
        Ok(())
    });
    let (result, _) = observe(false, &history.root, Some(hook), || {
        header(&fixture, &history)
    });
    std::fs::remove_dir(&path).unwrap();
    std::fs::rename(&displaced, &path).unwrap();
    assert!(result.is_err());
    assert!(
        !result
            .err()
            .unwrap()
            .to_string()
            .contains("ordinary header inspection refused")
    );
    header(&fixture, &history).unwrap();
}
