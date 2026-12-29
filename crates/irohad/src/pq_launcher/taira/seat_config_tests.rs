//! The join over a synthetic seat file. Its key is a marker and no key.

use super::*;
use std::cell::RefCell;
use tempfile::TempDir;

const KEY: &str = "SEAT-KEY-THAT-NOBODY-MAY-SEE";
const NETWORK: &str = "hash:4978D0BD15FC32B834672B27BBD8A03653B1DF060A1EEE7E9374D29AF3886D91#6774";

/// The files of a fixture. A run leaves no other one behind.
const NAMES: [&str; 3] = ["live.toml", "live.toml.old", "policy.toml"];

/// The steps of a run that finds the backup in place.
const BACKUP_FOUND: [Step; 2] = [
    Step::Backup(AtomicWriteStep::Published),
    Step::Backup(AtomicWriteStep::SyncDirectory),
];

/// The steps of the write of one file.
const WRITE: [AtomicWriteStep; 7] = [
    AtomicWriteStep::CreateTemp,
    AtomicWriteStep::WriteHead,
    AtomicWriteStep::WriteTail,
    AtomicWriteStep::SyncFile,
    AtomicWriteStep::Publish,
    AtomicWriteStep::Published,
    AtomicWriteStep::SyncDirectory,
];

const GENESIS_FILE: &str = "file = \"/srv/genesis.nrt\" # the old release read it\n";
const GOV: &str = "[gov]\nconviction_step_blocks = 7 # old\n";
const NEXUS: &str = "  [nexus] # lanes\nlane_count = 2\n";
const LANES: &str = "[nexus.staking]\nmax_validators = 30\n\n# between two shared tables\n\
                     [[nexus.lane_catalog]]\nalias = \"x\"\nmetadata = { a = \"]\",\n  b = \"[\" }\n";

const POLICY: &str = "# The settings of all four seats.\n\n[gov]\nconviction_step_blocks = 8\n\n\
                      # lanes\n[nexus]\nlane_count = 1\n[nexus.staking]\nmax_validators = 31\n\n# end\n";
const POLICY_TABLES: &str = "[gov]\nconviction_step_blocks = 8\n\n# lanes\n[nexus]\n\
                             lane_count = 1\n[nexus.staking]\nmax_validators = 31\n";

/// A seat's file. The arguments are the only lines that the command may touch.
fn file(genesis_file: &str, gov: &str, nexus: &str, lanes: &str) -> String {
    format!(
        r#"# one seat
chain = "{TAIRA_CHAIN_ID_V1}"   # odd   spacing stays
private_key = "{KEY}"
trusted_peers = [
  "a]b", # [gov]
  "c\"[d", 'e\',
]

[genesis]
{genesis_file}public_key = "ed0120"
expected_hash = "{NETWORK}"
[snapshot]
mode = "read_write"
upgrade_checkpoint = {{ height = 5527, block_hash = "00" }}

# above the shared table
{gov}# below it

[torii]
address = "127.0.0.1:18881"
note = """
[gov]
conviction_step_blocks = 9 ""\""""
[kura]
init_mode = "strict"
[sumeragi.keys]
allowed_algorithms = ["bls_normal"]
{nexus}[nexus.storage]
local_budget_bytes = 4097
# the seat's own budget
{lanes}
[soracloud_runtime.inrou]
enabled = false"#
    )
}

fn old() -> String {
    file(GENESIS_FILE, GOV, NEXUS, LANES)
}

/// The file after the join: the shared tables stand where the first of them stood.
fn new() -> String {
    file("", POLICY_TABLES, "", "")
}

/// The file of these tests has markers in place of keys, so no node starts with it. The tests of
/// [`check`] have a complete one.
const NO_CHECK: fn(&toml::Table) -> io::Result<()> = |_| Ok(());

/// Run the command's work without its last line.
fn edit(request: &Request, before: impl FnMut(Step) -> io::Result<()>) -> Result<String, Stopped> {
    let backup = Cell::new(Backup::NotChecked);
    edit_with(request, &backup, before, iroha_fs::sync_file, NO_CHECK)
}

/// The seat's folder, and a folder for the copies. The names of all copies end with `.old`.
struct Fixture {
    home: TempDir,
    copies: TempDir,
    request: Request,
}

impl Fixture {
    fn new(seat: &str, policy: &str) -> Self {
        let home = tempfile::tempdir().unwrap();
        let copies = tempfile::tempdir().unwrap();
        let request = Request {
            policy: home.path().join("policy.toml"),
            backup: copies.path().join("live.toml.old"),
            addresses: None,
            sections: None,
            config: home.path().join("live.toml"),
        };
        let fixture = Self {
            home,
            copies,
            request,
        };
        fixture.write("policy.toml", policy);
        fixture.write("live.toml.old", seat);
        fixture.write("live.toml", seat);
        fixture
    }

    /// The seat before the first run: there is no backup yet.
    fn without_backup() -> Self {
        let fixture = Self::new(&old(), POLICY);
        fs::remove_file(&fixture.request.backup).unwrap();
        fixture
    }

    /// A run in which this step fails.
    fn fail_at(&self, failing: Step) -> Result<String, Stopped> {
        edit(&self.request, |step| {
            if step == failing {
                return Err(refused("the disk failed"));
            }
            Ok(())
        })
    }

    #[cfg(unix)]
    fn mode(&self, name: &str) -> u32 {
        use std::os::unix::fs::PermissionsExt as _;
        let file = fs::metadata(self.folder(name).join(name)).unwrap();
        file.permissions().mode() & 0o7777
    }

    /// Where a file of this name lies.
    fn folder(&self, name: &str) -> &Path {
        if name.as_bytes().ends_with(b".old") {
            self.copies.path()
        } else {
            self.home.path()
        }
    }

    fn write(&self, name: &str, text: &str) {
        OwnerDirectory::open(self.folder(name))
            .unwrap()
            .write_atomic(name, text.as_bytes(), PublishMode::Replace)
            .unwrap();
    }

    fn run(&self) -> Result<String, Stopped> {
        edit(&self.request, |_| Ok(()))
    }

    /// The reason of a refusal, which leaves all files as they are.
    fn refusal(&self) -> String {
        let (seat, names) = (self.seat(), self.names());
        let Err(Stopped::Refused(reason)) = self.run() else {
            panic!("the command must refuse this");
        };
        assert_eq!((self.seat(), self.names()), (seat, names));
        reason.to_string()
    }

    fn seat(&self) -> String {
        fs::read_to_string(&self.request.config).unwrap()
    }

    fn backup(&self) -> String {
        fs::read_to_string(&self.request.backup).unwrap()
    }

    fn names(&self) -> Vec<String> {
        let mut names: Vec<_> = [&self.home, &self.copies]
            .into_iter()
            .flat_map(|folder| fs::read_dir(folder.path()).unwrap())
            .map(|entry| entry.unwrap().file_name().into_string().unwrap())
            .collect();
        names.sort();
        names
    }
}

/// The reason of the refusal, which leaves the seat's file as it is.
fn refusal(seat: &str, policy: &str) -> String {
    let fixture = Fixture::new(seat, policy);
    let reason = fixture.refusal();
    assert_eq!(fixture.seat(), seat);
    assert_eq!(fixture.names(), NAMES);
    reason
}

/// The settings that differ between [`old`] and [`new`], as the report names them.
const CHANGES: &str = "removed genesis.file\nchanged gov.conviction_step_blocks\n\
                       removed nexus.lane_catalog[].alias\n\
                       removed nexus.lane_catalog[].metadata.a\n\
                       removed nexus.lane_catalog[].metadata.b\n\
                       changed nexus.lane_count\nchanged nexus.staking.max_validators\n";

/// A run that replaces the file is always the one from [`old`] to [`new`] here.
fn report(genesis_file: &str, file: &str, backup: &str) -> String {
    let digest = hex::encode(Sha256::digest(POLICY));
    let changes = if file == "replaced" { CHANGES } else { "" };
    format!(
        "seat-config v1\npolicy-sha256 {digest}\ntables gov nexus\n\
         genesis.file {genesis_file}\nfile {file}\nbackup {backup}\n{changes}"
    )
}

#[test]
fn only_the_shared_tables_and_the_genesis_file_change() {
    let fixture = Fixture::new(&old(), POLICY);
    assert_eq!(
        fixture.run().unwrap(),
        report("removed", "replaced", "found")
    );
    assert_eq!(fixture.seat(), new());
    assert_eq!(fixture.names(), NAMES);
    #[cfg(unix)]
    assert_eq!(fixture.mode("live.toml"), 0o600);
}

#[test]
fn a_missing_backup_is_made_and_synced_before_the_seat_s_file_changes() {
    let fixture = Fixture::without_backup();
    let mut steps = Vec::new();
    let first = edit(&fixture.request, |step| {
        steps.push(step);
        if matches!(step, Step::Seat(_)) {
            // The copy is complete before the first step of the other write.
            assert_eq!(fixture.backup(), old());
        }
        Ok(())
    });
    assert_eq!(first.unwrap(), report("removed", "replaced", "made"));
    let expected = [WRITE.map(Step::Backup), WRITE.map(Step::Seat)].concat();
    assert_eq!(steps, expected);
    assert_eq!((fixture.seat(), fixture.backup()), (new(), old()));
    assert_eq!(fixture.names(), NAMES);
    assert_eq!(
        fixture.run().unwrap(),
        report("absent", "unchanged", "found")
    );
    assert_eq!(fixture.backup(), old());
}

/// The files are owner-only from the start: the reader of the seat's file takes no other mode.
#[cfg(unix)]
#[test]
fn the_backup_has_the_owner_and_the_mode_of_the_original() {
    use std::os::unix::fs::{MetadataExt as _, PermissionsExt as _};
    for mode in [0o400, 0o600] {
        let fixture = Fixture::without_backup();
        let original = &fixture.request.config;
        fs::set_permissions(original, fs::Permissions::from_mode(mode)).unwrap();
        let owner = fs::metadata(original).unwrap().uid();
        fixture.run().unwrap();
        assert_eq!(fixture.mode("live.toml.old"), mode);
        let copy = fs::metadata(&fixture.request.backup).unwrap();
        assert_eq!((copy.uid(), copy.nlink()), (owner, 1));
        assert_eq!(fixture.backup(), old());
    }
    let fixture = Fixture::without_backup();
    let original = &fixture.request.config;
    fs::set_permissions(original, fs::Permissions::from_mode(0o640)).unwrap();
    assert!(
        fixture
            .refusal()
            .starts_with("the seat's file \"live.toml\": ")
    );
}

#[test]
fn a_backup_that_cannot_be_made_or_synced_stops_the_run_before_the_seat_s_file() {
    let made = WRITE.map(|step| (Fixture::without_backup(), Step::Backup(step)));
    let found = BACKUP_FOUND.map(|step| (Fixture::new(&old(), POLICY), step));
    for (fixture, failing) in made.into_iter().chain(found) {
        let stopped = fixture.fail_at(failing).unwrap_err();
        assert!(matches!(stopped, Stopped::Refused(_)), "{failing:?}");
        let text = stopped.to_string();
        assert!(text.contains("the disk failed"), "{text}");
        assert!(
            text.ends_with("This command did not change the seat's file"),
            "{text}"
        );
        assert_eq!(fixture.seat(), old(), "{failing:?}");
        // Either there is no backup, or a complete one. Both let the next run finish.
        let names = fixture.names();
        if names.contains(&"live.toml.old".to_owned()) {
            assert_eq!(
                (names.as_slice(), fixture.backup()),
                (&NAMES.map(str::to_owned)[..], old())
            );
        } else {
            assert_eq!(names, ["live.toml", "policy.toml"], "{failing:?}");
        }
        fixture.run().unwrap();
        assert_eq!((fixture.seat(), fixture.backup()), (new(), old()));
    }
}

/// The mode is read once, before the copy is made. Whatever it was, the copy stays owner-only.
#[cfg(unix)]
#[test]
fn a_copy_of_a_file_that_others_can_read_is_still_owner_only() {
    use std::os::unix::fs::PermissionsExt as _;
    for (original, expected) in [
        (0o600, 0o600),
        (0o400, 0o400),
        (0o644, 0o600),
        (0o444, 0o400),
        (0o777, 0o600),
    ] {
        let fixture = Fixture::without_backup();
        let folder = OwnerDirectory::open(fixture.copies.path()).unwrap();
        let original = fs::Permissions::from_mode(original);
        let name = std::ffi::OsStr::new("live.toml.old");
        make_backup(&folder, name, old().as_bytes(), &original, |_| Ok(())).unwrap();
        assert_eq!(fixture.mode("live.toml.old"), expected, "{original:?}");
    }

    // The whole run: the seat's file is opened to others while the copy is made.
    let fixture = Fixture::without_backup();
    let result = edit(&fixture.request, |step| {
        if step == Step::Backup(AtomicWriteStep::CreateTemp) {
            fs::set_permissions(&fixture.request.config, fs::Permissions::from_mode(0o644))?;
        }
        Ok(())
    });
    assert!(matches!(result, Err(Stopped::Refused(_))));
    assert_eq!(fixture.mode("live.toml.old"), 0o600);
    assert_eq!((fixture.seat(), fixture.backup()), (old(), old()));
}

/// A second run with a corrected policy file and another name for the backup would copy the file
/// that the first run made. The old release does not start with that one.
#[test]
fn a_file_that_an_earlier_run_changed_is_not_called_the_old_file() {
    let mut fixture = Fixture::without_backup();
    fixture.run().unwrap();
    let corrected = POLICY.replace("max_validators = 31", "max_validators = 32");
    fixture.write("policy.toml", &corrected);
    fixture.request.backup = fixture.copies.path().join("second.old");
    assert_eq!(
        fixture.refusal(),
        "there is no file at the path of --backup, and the seat's file has no genesis.file; an \
         earlier run seems to have changed it, so a copy made now would not be the old file; name \
         the copy of that run, and if the policy file has changed since, put that copy back first; \
         if the old file never had genesis.file, make the copy by hand"
    );
    // A copy made by hand is taken, because the command cannot know. The report says so.
    fixture.write("second.old", &fixture.seat());
    let report = fixture.run().unwrap();
    let doubt = "\nbackup found, but it has no genesis.file, so it may not be the old file that a \
                 rollback needs\n";
    assert!(
        report.ends_with(&format!("{doubt}changed nexus.staking.max_validators\n")),
        "{report}"
    );
    assert!(fixture.run().unwrap().ends_with(doubt));
    // The last line says so too, with a first word that a script can stop at.
    let copy = fs::canonicalize(&fixture.request.backup).unwrap();
    let line = format!(
        "BACKUP-DOUBTFUL: The file at {copy:?} was there before this run and holds this seat's \
         keys. It has no genesis.file, so it may not be the old file that a rollback needs"
    );
    assert_eq!(last_lines(&fixture, |_| Ok(())), [line]);

    // The right way: the first copy goes back, and is named again.
    fixture.request.backup = fixture.copies.path().join("live.toml.old");
    fixture.write("live.toml", &fixture.backup());
    let report = fixture.run().unwrap();
    assert!(
        report.ends_with(&format!("\nfile replaced\nbackup found\n{CHANGES}")),
        "{report}"
    );
    assert_eq!(fixture.backup(), old());
}

/// The syncs themselves, not only the steps that announce them.
#[cfg(unix)]
#[test]
fn a_backup_that_was_found_is_synced_before_the_seat_s_file_is_touched() {
    use std::os::unix::fs::MetadataExt as _;
    let fixture = Fixture::new(&old(), POLICY);
    let number = |path: &Path| fs::metadata(path).unwrap().ino();
    let backup = number(&fixture.request.backup);
    let folder = number(fixture.copies.path());
    // The first run replaces the seat's file, and the second one changes nothing.
    for file in ["replaced", "unchanged"] {
        let log = RefCell::new(Vec::new());
        let result = edit_with(
            &fixture.request,
            &Cell::new(Backup::NotChecked),
            |step| {
                if matches!(step, Step::Seat(_)) {
                    log.borrow_mut().push(None);
                }
                Ok(())
            },
            |synced| {
                log.borrow_mut().push(Some(synced.metadata()?.ino()));
                iroha_fs::sync_file(synced)
            },
            NO_CHECK,
        );
        assert!(result.unwrap().contains(&format!("\nfile {file}\n")));
        let log = log.into_inner();
        assert_eq!(log[..3], [Some(backup), Some(folder), None], "{file}");
    }
}

#[test]
fn a_backup_that_cannot_be_synced_is_not_relied_on() {
    let replaced = Fixture::new(&old(), POLICY);
    replaced.run().unwrap();
    for fixture in [
        Fixture::without_backup(),
        Fixture::new(&old(), POLICY),
        replaced,
    ] {
        let seat = fixture.seat();
        // The first sync is that of the backup, the second one that of its folder.
        for failing in 0..2 {
            let calls = Cell::new(0);
            let result = edit_with(
                &fixture.request,
                &Cell::new(Backup::NotChecked),
                |step| {
                    assert!(matches!(step, Step::Backup(_)), "{step:?}");
                    Ok(())
                },
                |_| {
                    if calls.replace(calls.get() + 1) == failing {
                        return Err(refused("the disk failed"));
                    }
                    Ok(())
                },
                NO_CHECK,
            );
            assert_eq!(
                result.unwrap_err().to_string(),
                "Seat configuration refused (the backup \"live.toml.old\": the disk failed). This \
                 command did not change the seat's file"
            );
            assert_eq!((fixture.seat(), fixture.backup()), (seat.clone(), old()));
        }
    }
}

/// Everything that a run says at its end, however it ends.
fn last_lines(fixture: &Fixture, before: impl Fn(Step) -> io::Result<()>) -> Vec<String> {
    let lines = RefCell::new(Vec::new());
    let say = |line: &str| lines.borrow_mut().push(line.to_owned());
    // The result does not matter here, and neither does a panic of the node's parser.
    let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        let last_line = LastLine::new(&fixture.request, &say);
        edit_with(
            &fixture.request,
            &last_line.backup,
            &before,
            iroha_fs::sync_file,
            NO_CHECK,
        )
        .is_ok()
    }));
    lines.into_inner()
}

#[test]
fn the_last_line_says_where_the_copy_is_and_when_to_remove_it() {
    let fixture = Fixture::without_backup();
    let path = fs::canonicalize(fixture.copies.path())
        .unwrap()
        .join("live.toml.old");
    let made = format!(
        "BACKUP-MADE: A copy of the seat's key-bearing file now exists at {path:?}. It must be \
         removed after the cut is confirmed or a rollback is done"
    );
    let found = format!(
        "BACKUP-FOUND: The file at {path:?} was there before this run. It is a copy of this \
         seat's old file and holds its keys"
    );
    assert!(!made.contains(KEY));
    let fail_at = |failing: Step| {
        move |step: Step| {
            if step == failing {
                return Err(refused("the disk failed"));
            }
            Ok(())
        }
    };
    // Before the copy is in place there is nothing to speak of.
    let unpublished = Step::Backup(AtomicWriteStep::Publish);
    assert!(last_lines(&fixture, fail_at(unpublished)).is_empty());
    // From then on every run says it, also one that fails: made, found, replaced, unchanged.
    for (failing, expected) in [
        (Step::Backup(AtomicWriteStep::Published), &made),
        (Step::Backup(AtomicWriteStep::SyncDirectory), &found),
        (Step::Seat(AtomicWriteStep::CreateTemp), &found),
        (Step::Seat(AtomicWriteStep::Published), &found),
        (Step::Seat(AtomicWriteStep::SyncDirectory), &found),
    ] {
        assert_eq!(
            last_lines(&fixture, fail_at(failing)),
            [expected.as_str()],
            "{failing:?}"
        );
    }
    assert_eq!(last_lines(&fixture, |_| Ok(())), [found.as_str()]);
    // A panic after the check, and one after the copy is made.
    let panics = |step: Step| -> io::Result<()> { panic!("{step:?}") };
    assert_eq!(last_lines(&fixture, panics), [found.as_str()]);
    fs::remove_file(&fixture.request.backup).unwrap();
    fixture.write("live.toml", &old());
    let panics_later = |step: Step| -> io::Result<()> {
        assert_ne!(step, Step::Seat(AtomicWriteStep::CreateTemp));
        Ok(())
    };
    assert_eq!(last_lines(&fixture, panics_later), [made.as_str()]);
}

/// Each run ends early while a file is at the path of the backup. The last line says what the
/// run knows about that file, and speaks of removing none that the run did not make.
#[test]
fn a_run_that_ends_early_still_speaks_of_the_file_at_the_path_of_the_backup() {
    // A line break in the path must not add a line, because scripts read the first word.
    #[cfg(unix)]
    for (path, escaped, word) in [
        (
            "a\nBACKUP-FOUND: b/c.old",
            "/a\\nBACKUP-FOUND: b/c.old\"",
            "BACKUP-NOT-CHECKED: ",
        ),
        (
            "a\nBACKUP-FOUND: b",
            "/a\\nBACKUP-FOUND: b\" was not",
            "BACKUP-REFUSED: ",
        ),
    ] {
        let mut fixture = Fixture::new(&old(), POLICY);
        fixture.request.backup = fixture.copies.path().join(path);
        let path = &fixture.request.backup;
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, KEY).unwrap();
        let lines = last_lines(&fixture, |step| panic!("the run went on: {step:?}"));
        assert_eq!(lines.len(), 1, "{lines:?}");
        assert!(lines[0].starts_with(word), "{lines:?}");
        assert!(lines[0].contains(escaped), "{lines:?}");
        assert!(!lines[0].contains('\n'), "{lines:?}");
    }

    let zero = POLICY.replace("conviction_step_blocks = 8", "conviction_step_blocks = 0");
    let foreign = old().replace(TAIRA_CHAIN_ID_V1, "00000000-0000-0000-0000-000000000000");
    let other_seat = old().replace("18881", "18882");
    // A first run with a policy file that was corrected since. The copy is the true old file.
    let earlier = new().replace("conviction_step_blocks = 8", "conviction_step_blocks = 6");
    for (name, text, word) in [
        ("policy.toml", "[gov\n", "BACKUP-NOT-CHECKED"),
        (".iroha-fs-1-0.tmp", KEY, "BACKUP-NOT-CHECKED"),
        ("live.toml", foreign.as_str(), "BACKUP-NOT-CHECKED"),
        ("live.toml.old", "something else", "BACKUP-REFUSED"),
        ("live.toml.old", other_seat.as_str(), "BACKUP-REFUSED"),
        ("live.toml", earlier.as_str(), "BACKUP-REFUSED"),
        // This one makes the node's parser panic, after the backup is checked.
        ("policy.toml", zero.as_str(), "BACKUP-FOUND"),
    ] {
        let mut fixture = Fixture::new(&old(), POLICY);
        fixture.write(name, text);
        let path = fs::canonicalize(&fixture.request.backup).unwrap();
        let expected = match word {
            "BACKUP-NOT-CHECKED" => {
                format!("{word}: This run ended before it looked at the file at {path:?}")
            }
            "BACKUP-REFUSED" => format!(
                "{word}: The file at {path:?} was not accepted as this seat's backup; the line \
                 before says why. It must be KEPT: it can be the only true old file, and it can \
                 hold a seat's keys. This run cannot tell, because it refuses the true old file \
                 too once policy.toml or the seat's file has changed. This run did not change it"
            ),
            _ => format!(
                "{word}: The file at {path:?} was there before this run. It is a copy of this \
                 seat's old file and holds its keys"
            ),
        };
        assert!(!expected.contains("remove"));
        let untouched =
            |step: Step| -> io::Result<()> { panic!("{name}: the run went on: {step:?}") };
        assert_eq!(last_lines(&fixture, untouched), [expected], "{name}");

        // There is nothing to say about a file that is not there.
        fixture.request.backup = fixture.copies.path().join("absent");
        let lines = last_lines(&fixture, |_| Err(refused("no write here")));
        assert!(lines.is_empty(), "{name}: {lines:?}");
    }
}

/// Somebody who removes the copies one day must not meet a file that a seat needs.
#[test]
fn a_seat_s_file_or_folder_is_no_place_for_the_backup() {
    let place = |folder: &Path, name: &str| {
        let found = fs::canonicalize(folder).unwrap().join(name);
        let found = found.to_str().unwrap();
        format!(
            "the path of --backup has the name of a seat's file or lies in a seat's folder, \
             because of {found:?}; name a file in a folder that is only for the copies"
        )
    };
    // The folder of another seat, whose file has the same content by chance.
    let other = tempfile::tempdir().unwrap();
    OwnerDirectory::open(other.path())
        .unwrap()
        .write_atomic("live.toml", old().as_bytes(), PublishMode::CreateNew)
        .unwrap();
    fs::create_dir(other.path().join("copies")).unwrap();
    let mut fixture = Fixture::without_backup();
    let of_other = place(other.path(), "live.toml");
    let of_seat = place(fixture.home.path(), "live.toml");
    let [lower, upper] = ["live.toml", "LIVE.toml"].map(|name| place(fixture.copies.path(), name));
    for (path, exists, place) in [
        (other.path().join("live.toml"), true, &of_other),
        (other.path().join("live.toml.old"), false, &of_other),
        (other.path().join("copies/seat-1.old"), false, &of_other),
        (fixture.home.path().join("live.toml.old"), false, &of_seat),
        (fixture.home.path().join("policy.toml"), true, &of_seat),
        (fixture.copies.path().join("live.toml"), false, &lower),
        (fixture.copies.path().join("LIVE.toml"), false, &upper),
    ] {
        fixture.request.backup = path;
        let path = &fixture.request.backup;
        assert_eq!(&fixture.refusal(), place, "{path:?}");
        assert_eq!(path.exists(), exists, "{path:?}");
        let lines = last_lines(&fixture, |step| panic!("the run went on: {step:?}"));
        assert_eq!(lines.len(), usize::from(exists), "{lines:?}");
        for line in lines {
            assert!(line.starts_with("BACKUP-REFUSED: "), "{line}");
            assert!(!line.contains("remove"), "{line}");
        }
    }
    let kept = fs::read_to_string(other.path().join("live.toml")).unwrap();
    assert_eq!(kept, old());

    // A seat's file may have another name. Its folder is a seat's all the same.
    fs::rename(
        other.path().join("live.toml"),
        other.path().join("seat.toml"),
    )
    .unwrap();
    let config = fixture.home.path().join("seat.toml");
    fs::rename(&fixture.request.config, &config).unwrap();
    fixture.request.config = config;
    for folder in [fixture.home.path(), other.path()] {
        fixture.request.backup = folder.join("seat-1.old");
        assert_eq!(fixture.refusal(), place(folder, "seat.toml"), "{folder:?}");
    }
    fixture.request.backup = fixture.copies.path().join("seat-1.old");
    fixture.run().unwrap();
    assert_eq!(fixture.backup(), old());
}

#[test]
fn a_second_run_changes_nothing() {
    let fixture = Fixture::new(&old(), POLICY);
    fixture.run().unwrap();
    let mut steps = Vec::new();
    let again = edit(&fixture.request, |step| {
        steps.push(step);
        Ok(())
    });
    assert_eq!(again.unwrap(), report("absent", "unchanged", "found"));
    // Nothing is written. The files are only synced, in case the first run could not do it.
    let synced = Step::Seat(AtomicWriteStep::SyncDirectory);
    assert_eq!(steps, [BACKUP_FOUND.as_slice(), &[synced]].concat());
    assert_eq!(fixture.seat(), new());
    assert_eq!(fixture.names(), NAMES);
}

#[test]
fn the_old_file_survives_a_failure_before_the_rename() {
    for failing in [
        AtomicWriteStep::CreateTemp,
        AtomicWriteStep::WriteHead,
        AtomicWriteStep::WriteTail,
        AtomicWriteStep::SyncFile,
        AtomicWriteStep::Publish,
    ] {
        let fixture = Fixture::new(&old(), POLICY);
        let result = fixture.fail_at(Step::Seat(failing));
        assert_eq!(
            result.unwrap_err().to_string(),
            "Seat configuration refused (the disk failed). This command did not change the seat's file",
            "{failing:?}"
        );
        assert_eq!(fixture.seat(), old(), "{failing:?}");
        assert_eq!(fixture.names(), NAMES, "{failing:?}");
    }
}

#[test]
fn a_failure_after_the_rename_says_that_the_new_text_is_in_place() {
    let expected = "The seat's file holds the new text, but a later step failed \
                    (the disk failed). A power cut could still bring the old file back. Run the \
                    same command again before any other step";
    for failing in [AtomicWriteStep::Published, AtomicWriteStep::SyncDirectory] {
        let fixture = Fixture::new(&old(), POLICY);
        let result = fixture.fail_at(Step::Seat(failing));
        assert_eq!(result.unwrap_err().to_string(), expected, "{failing:?}");
        assert_eq!(fixture.seat(), new(), "{failing:?}");
        assert_eq!(fixture.names(), NAMES, "{failing:?}");

        // The next run must not report success while the folder cannot be synced.
        let again = fixture.fail_at(Step::Seat(AtomicWriteStep::SyncDirectory));
        assert_eq!(again.unwrap_err().to_string(), expected, "{failing:?}");
        assert_eq!(
            fixture.run().unwrap(),
            report("absent", "unchanged", "found")
        );
    }
}

/// The parser panics on this value. It must do so before the write begins: the first step would
/// panic with another text.
#[test]
#[should_panic(expected = "governance.conviction_step_blocks must be non-zero")]
fn a_panic_of_the_parser_comes_before_the_write() {
    let policy = POLICY.replace("conviction_step_blocks = 8", "conviction_step_blocks = 0");
    let fixture = Fixture::new(&old(), &policy);
    let _ = edit(&fixture.request, |step| panic!("the write began: {step:?}"));
}

#[test]
fn an_edit_saved_during_the_run_is_kept() {
    let fixture = Fixture::new(&old(), POLICY);
    let edited = old() + "\n# saved by somebody else\n";
    let result = edit(&fixture.request, |step| {
        if step == Step::Seat(AtomicWriteStep::Publish) {
            fixture.write("live.toml", &edited);
        }
        Ok(())
    });
    // The file did change, but not by this command.
    assert_eq!(
        result.unwrap_err().to_string(),
        "Seat configuration refused (the seat's file changed while this command ran). \
         This command did not change the seat's file"
    );
    assert_eq!(fixture.seat(), edited);
    assert_eq!(fixture.names(), NAMES);
}

#[test]
fn nothing_is_replaced_that_the_backup_does_not_hold() {
    let wrong = "the backup does not hold the seat's file as it was before this command";
    let mut fixture = Fixture::new(&old(), POLICY);
    let backup = fixture.request.backup.clone();
    fixture.write("live.toml.old", &(old() + "\n"));
    assert_eq!(fixture.refusal(), wrong);
    // An error of the backup says that it is the backup's.
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        fs::set_permissions(&backup, fs::Permissions::from_mode(0o644)).unwrap();
        let refusal = fixture.refusal();
        let of_backup = "the backup \"live.toml.old\": ";
        assert!(refusal.starts_with(of_backup), "{refusal}");
    }
    fs::remove_file(&backup).unwrap();
    fixture.request.backup = fixture.request.config.clone();
    assert_eq!(fixture.refusal(), "the backup is the seat's file itself");
    fixture.request.backup = backup;
    // A second name of the same file is no copy: the seat's file must have one name only.
    #[cfg(unix)]
    {
        fs::hard_link(&fixture.request.config, &fixture.request.backup).unwrap();
        fixture.refusal();
        fs::remove_file(&fixture.request.backup).unwrap();
    }

    // After the replacement the backup must still be the file that was replaced.
    fixture.write("live.toml.old", &old());
    fixture.run().unwrap();
    assert_eq!(
        fixture.run().unwrap(),
        report("absent", "unchanged", "found")
    );
    fixture.write("live.toml.old", &old().replace("18881", "18882"));
    assert_eq!(fixture.refusal(), wrong);
    // And nobody can make it from the new file.
    fs::remove_file(&fixture.request.backup).unwrap();
    assert_eq!(
        fixture.refusal(),
        "there is no file at the path of --backup, and the seat's file has no genesis.file; an \
         earlier run seems to have changed it, so a copy made now would not be the old file; name \
         the copy of that run, and if the policy file has changed since, put that copy back first; \
         if the old file never had genesis.file, make the copy by hand"
    );
}

#[test]
fn an_unfinished_file_of_a_killed_run_is_reported() {
    let expected = "the unfinished file \".iroha-fs-1-0.tmp\" lies beside the seat's file or the \
                    backup and can hold a seat's keys; this run did not make it: another run is at \
                    work, or one was killed; run one seat after the other, and see the run sheet";
    let unfinished = ".iroha-fs-1-0.tmp";
    let mut fixture = Fixture::new(&old(), POLICY);
    fixture.write(unfinished, KEY);
    assert_eq!(fixture.refusal(), expected);
    fs::remove_file(fixture.home.path().join(unfinished)).unwrap();
    fixture.run().unwrap();
    // A kill right after the rename leaves none, but an older one is still reported.
    fixture.write(unfinished, KEY);
    assert_eq!(fixture.refusal(), expected);

    // The write of the backup can be killed too, in the folder of the backup.
    fs::remove_file(fixture.home.path().join(unfinished)).unwrap();
    let backups = tempfile::tempdir().unwrap();
    let folder = OwnerDirectory::open(backups.path()).unwrap();
    for (name, text) in [("live.toml.old", old().as_str()), (unfinished, KEY)] {
        folder
            .write_atomic(name, text.as_bytes(), PublishMode::Replace)
            .unwrap();
    }
    fixture.request.backup = backups.path().join("live.toml.old");
    assert_eq!(fixture.refusal(), expected);
    fs::remove_file(backups.path().join(unfinished)).unwrap();
    fixture.run().unwrap();
}

/// The time of a copy is often part of its name, and the writer here takes no colon.
#[cfg(unix)]
#[test]
fn a_name_that_is_not_portable_is_named_and_stops_only_its_own_file() {
    let odd = "live.toml.2026-12-25T10:00";
    let mut fixture = Fixture::without_backup();
    fs::write(fixture.home.path().join(odd), KEY).unwrap();
    fixture.run().unwrap();
    assert_eq!(fixture.seat(), new());

    fixture.request.backup = fixture.copies.path().join(odd);
    assert_eq!(
        fixture.refusal(),
        "the backup \"live.toml.2026-12-25T10:00\": file name has a nonportable spelling"
    );
}

#[test]
fn a_shared_setting_outside_its_table_is_refused() {
    let outside = "a gov, nexus or oracle setting stands outside its table";
    for (line, gov, nexus, lanes) in [
        ("gov.conviction_step_blocks = 9", "", NEXUS, LANES),
        ("\"gov\" = { conviction_step_blocks = 9 }", "", NEXUS, LANES),
        ("oracle.history_depth = 9", GOV, NEXUS, LANES),
    ] {
        let seat = file("", gov, nexus, lanes).replace("chain =", &format!("{line}\nchain ="));
        assert_eq!(refusal(&seat, POLICY), outside, "{line}");
    }
    let alone = file("", GOV, "", "").replace("[nexus.storage]\nlocal_budget_bytes = 4097\n", "");
    let seat = alone.replace("chain =", "nexus.lane_count = 2\nchain =");
    assert_eq!(refusal(&seat, POLICY), outside);
    let seat = alone.replace("[kura]", "[nexus]\nstorage.local_budget_bytes = 1\n[kura]");
    assert_eq!(
        refusal(&seat, POLICY),
        "the storage settings stand inside [nexus]; they need their own table [nexus.storage]"
    );
    let seat = old().replace("[kura]", "[oracle]\nhistory_depth = 9\n[kura]");
    assert_eq!(
        refusal(&seat, POLICY),
        "the seat's file has an [oracle] table and the policy file has none"
    );
    for line in ["extends = \"base.toml\"", "profile = \"x\""] {
        let seat = old().replace("chain =", &format!("{line}\nchain ="));
        assert_eq!(
            refusal(&seat, POLICY),
            "the file uses `extends` or a profile"
        );
    }
}

#[test]
fn the_policy_file_holds_the_shared_tables_and_nothing_else() {
    let wrong =
        "the policy file must hold exactly [gov], [nexus] without storage, and [oracle] if set";
    for policy in [
        POLICY.to_owned() + "[torii]\naddress = \"127.0.0.1:1\"\n",
        POLICY.to_owned() + "[nexus.storage]\nlocal_budget_bytes = 1\n",
        POLICY.replace("[gov]", "[oracle]"),
        "gov.conviction_step_blocks = 8\n[nexus]\nlane_count = 1\n".to_owned(),
        "[gov]\nconviction_step_blocks = 8\n".to_owned(),
    ] {
        assert_eq!(refusal(&old(), &policy), wrong, "{policy}");
    }
    assert_eq!(refusal(&old(), "# empty\n"), "the policy file is empty");
    assert_eq!(refusal(&old(), "[gov\n"), "the policy file is not TOML");
    // The node's own parser reads the new tables before the old file goes.
    assert_eq!(
        refusal(&old(), &POLICY.replace("lane_count = 1", "lane_count = 0")),
        "the node refuses a policy setting; its --check-config says which"
    );
}

#[test]
fn an_oracle_table_of_the_policy_file_is_joined_too() {
    let oracle = "[oracle]\nhistory_depth = 64\n";
    let policy = POLICY_TABLES.to_owned() + oracle;
    let fixture = Fixture::new(&old(), &policy);
    let report = fixture.run().unwrap();
    assert!(report.contains("\ntables gov nexus oracle\n"));
    assert_eq!(fixture.seat(), file("", &policy, "", ""));
}

#[test]
fn a_file_that_does_not_fit_the_cut_is_refused() {
    for (from, to, expected) in [
        (
            "hash:4978D0BD15FC32B834672B27BBD8A03653B1DF060A1EEE7E9374D29AF3886D91#6774",
            "hash:0000000000000000000000000000000000000000000000000000000000000001#C50E",
            "genesis.expected_hash is not that of the original Taira network",
        ),
        (
            "public_key = \"ed0120\"\n",
            "",
            "genesis.public_key is missing",
        ),
        (
            "upgrade_checkpoint =",
            "other =",
            "snapshot.upgrade_checkpoint is missing",
        ),
        (
            "\"read_write\"",
            "\"disabled\"",
            "snapshot.mode does not allow a restore",
        ),
        ("\"strict\"", "\"fast\"", "kura.init_mode is not strict"),
        (
            TAIRA_CHAIN_ID_V1,
            "00000000-0000-0000-0000-000000000000",
            "chain is not that of the original Taira network",
        ),
        (
            "[\"bls_normal\"]",
            "[\"bls_normal\", \"ml-dsa\"]",
            "sumeragi.keys.allowed_algorithms is not ['bls_normal']",
        ),
        (
            "allowed_algorithms =",
            "other =",
            "sumeragi.keys.allowed_algorithms is not ['bls_normal']",
        ),
        (
            "enabled = false",
            "enabled = true",
            "soracloud_runtime.inrou.enabled is not false",
        ),
    ] {
        let seat = old();
        assert_eq!(seat.matches(from).count(), 1, "{from}");
        assert_eq!(refusal(&seat.replace(from, to), POLICY), expected);
    }
}

#[test]
fn a_file_without_shared_tables_gets_them_at_the_end() {
    let seat = file("", "", "", "").replace("[nexus.storage]\nlocal_budget_bytes = 4097\n", "");
    assert!(!seat.ends_with('\n'));
    let fixture = Fixture::new(&seat, POLICY);
    fixture.run().unwrap();
    assert_eq!(fixture.seat(), format!("{seat}\n{POLICY_TABLES}"));
}

#[test]
fn no_key_file_is_opened() {
    let fixture = Fixture::new("", POLICY);
    let key = fixture.home.path().join("node.key");
    std::fs::write(&key, KEY).unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        std::fs::set_permissions(&key, std::fs::Permissions::from_mode(0o000)).unwrap();
    }
    let inline = format!("private_key = \"{KEY}\"");
    let named = |text: String| {
        assert!(text.contains(&inline));
        text.replace(&inline, &format!("private_key_file = '{}'", key.display()))
    };
    fixture.write("live.toml.old", &named(old()));
    fixture.write("live.toml", &named(old()));
    fixture.run().unwrap();
    assert_eq!(fixture.seat(), named(new()));
}

#[test]
fn a_file_with_windows_line_ends_is_joined() {
    let windows = |text: &str| text.replace('\n', "\r\n");
    let fixture = Fixture::new(&windows(&old()), POLICY);
    fixture.run().unwrap();
    // The policy text keeps its own line ends.
    let expected = windows(&file("", "@\n", "", "")).replace("@\r\n", POLICY_TABLES);
    assert_eq!(fixture.seat(), expected);
}

#[test]
fn the_storage_table_may_stand_before_the_nexus_table() {
    let seat = file(GENESIS_FILE, GOV, "", &format!("{NEXUS}{LANES}"));
    let fixture = Fixture::new(&seat, POLICY);
    fixture.run().unwrap();
    assert_eq!(fixture.seat(), new());
}

#[test]
fn a_byte_order_mark_stays() {
    let fixture = Fixture::new(&format!("\u{feff}{}", old()), POLICY);
    fixture.run().unwrap();
    assert_eq!(fixture.seat(), format!("\u{feff}{}", new()));
}

#[test]
fn a_file_that_cannot_be_edited_line_by_line_is_refused() {
    let twice = "mode = \"read_write\"\n";
    for seat in [old() + "\n[gov]\n", old().replace(twice, &twice.repeat(2))] {
        assert_eq!(refusal(&seat, POLICY), "the seat's file is not TOML");
    }
    let text = old();
    let (before, rest) = text.split_once("[genesis]").unwrap();
    let (_, after) = rest.split_once("[snapshot]").unwrap();
    let inline = format!(
        "{before}genesis = {{ file = \"/srv/genesis.nrt\", public_key = \"ed0120\", \
         expected_hash = \"{NETWORK}\" }}\n[snapshot]{after}"
    );
    assert_eq!(
        refusal(&inline, POLICY),
        "the tables cannot be replaced without changing another setting"
    );
}

#[test]
fn the_command_line_needs_a_policy_a_backup_and_one_file() {
    let parse = |line: &[&str]| {
        let line = std::iter::once(&"seat-config").chain(line);
        super::super::policy_sections::arguments::<Request>("seat-config", line.map(Into::into))
    };
    let complete = ["--policy", "policy.toml", "--backup", "old", "live.toml"];
    assert!(parse(&complete).is_ok_and(|request| request.backup == Path::new("old")));
    let wrong = "Invalid arguments. See iroha3d_taira seat-config --help".to_owned();
    for line in [
        &["--policy", "policy.toml", "live.toml"][..],
        &["--backup", "old", "live.toml"],
        &[complete.as_slice(), &[KEY]].concat(),
    ] {
        // The whole text is known, so nothing of the line is repeated.
        assert_eq!(parse(line).err(), Some((wrong.clone(), false)));
    }
}

#[test]
fn a_statement_ends_where_toml_ends_it() {
    let text = "a = 1\r\n\r\n  # c = 2\r\nb.\"x.y\" = '''\n[no]''''' # '\n\
                [[t]] # \"\nd = [ # ]\n [1, 2], { e = \"\\\"]\" },\n]\n[t.u]\nf = \"\"";
    let found = statements(text).unwrap();
    let lines: Vec<_> = found
        .iter()
        .map(|line| {
            let path = [line.table.as_slice(), line.setting.as_slice()].concat();
            (path.join("/"), &text[line.lines.clone()])
        })
        .collect();
    let expected = [
        ("a", "a = 1\r\n"),
        ("b/x.y", "b.\"x.y\" = '''\n[no]''''' # '\n"),
        ("t", "[[t]] # \"\n"),
        ("t/d", "d = [ # ]\n [1, 2], { e = \"\\\"]\" },\n]\n"),
        ("t/u", "[t.u]\n"),
        ("t/u/f", "f = \"\""),
    ];
    assert_eq!(
        lines,
        expected
            .map(|(path, line)| (path.to_owned(), line))
            .to_vec()
    );
}
