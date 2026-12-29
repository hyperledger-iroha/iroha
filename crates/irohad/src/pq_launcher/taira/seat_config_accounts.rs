//! The account addresses in a seat's settings: where they stand, and their text in this release.
//!
//! An address of the old release holds the key of its account. One of this release holds a
//! commitment to it, and the accounts of contracts, bridges and the gas custody got a class of
//! their own. The old text does not show that class, so nothing is computed here. The converter
//! writes the old and the new text of every account into one table (`taira-verify-history
//! --migration address-table`), and this module only looks texts up. An address that is not in
//! the table is refused by the name of its setting. No message repeats an address.

use super::*;
use iroha_data_model::account::{
    AccountClass, AccountIdBytes, AccountIdBytesError, address::I105_SYMBOLS,
};
use std::collections::BTreeSet;

/// The number that every address of the original network depends on.
pub(in super::super) const DISCRIMINANT: u16 = 369;

// The launcher, which has it too, exists only on Unix hosts.
#[cfg(unix)]
const _: () = assert!(DISCRIMINANT == crate::taira_runtime_signer::TAIRA_CHAIN_DISCRIMINANT_V1);

/// First line of the converter's table.
const TABLE_HEADER: &str = "old\tnew\tclass\n";

/// The table has one line of about 250 bytes for each account of the State.
const TABLE_LIMIT: usize = 64 << 20;

/// A lane manifest is much smaller. The node has its own limit.
const MANIFEST_LIMIT: usize = 4 << 20;

/// Every address of the two releases has more characters than this.
const SHORTER_THAN_ANY_ADDRESS: usize = 40;

/// First line of [`survey`]. Another format needs another number.
const SURVEY_HEADER: &str = "account-settings v1";

/// Every setting whose text is or contains an account, from the parser of this release. `[]`
/// stands for any place in a list, and `*` for a name that the operator chose.
///
/// An old address in any other setting is refused, because nobody has looked at what the node
/// does with it. So a missing line here stops the command and does not leave an old address.
const ACCOUNTS: [&str; 41] = [
    "gov.citizenship_escrow_account",
    "gov.bond_escrow_account",
    "gov.slash_receiver_account",
    "gov.viral_incentive_pool_account",
    "gov.viral_escrow_account",
    "gov.sorafs_pin_fee_treasury_account",
    "gov.sorafs_provider_owners.*",
    "gov.sorafs_telemetry.submitters.[]",
    "gov.sorafs_telemetry.per_provider_submitters.*.[]",
    "oracle.reward_pool",
    "oracle.slash_receiver",
    "nexus.staking.stake_escrow_account_id",
    "nexus.staking.slash_sink_account_id",
    "nexus.lane_catalog.[].settlement_buffer.account_id",
    "nexus.dataspace_catalog.[].fee_sponsor_program_id",
    // The parser takes any text here, and the router never finds a match for an old address.
    "nexus.routing_policy.rules.[].matcher.account",
    "network.soranet_vpn.operator_account_id",
    "torii.account_onboarding.authority",
    "torii.account_onboarding.fee_sponsor_program_id",
    "torii.faucet.authority",
    // The parser takes any text here, and clients get it as it is.
    "torii.api_fee_receiver",
    // The parser takes any text in these two, and Torii refuses an old address when it starts.
    "torii.iso_bridge.signer.account_id",
    "torii.iso_bridge.account_aliases.[].account_id",
    "soracloud_runtime.submission.fee_program_id",
    "soracloud_runtime.submission.signer.authority",
    "musubi_publication.pin_transaction_authority",
    "musubi_publication.installation.ingress_broker",
    "sorafs.appeal_finance_settlement.submitter_signers.[].authority",
    "sorafs.storage.moderation_orchestrator.maintenance_authority",
    "sorafs.storage.native_transaction_signers.*.authority",
    "sorafs.storage.stream_tokens.native.operator",
    "sorafs.storage.stream_tokens.native.fee_payment_json",
    "sorafs.storage.stream_tokens.admission_native.operator",
    "sorafs.storage.stream_tokens.admission_native.observer",
    "sorafs.storage.stream_tokens.admission_native.reputation_recorder",
    "sorafs.storage.stream_tokens.admission_native.fee_payment_json",
    "sorafs.repair.source.authority",
    "sorafs.repair.recovery.authority",
    "sorafs.repair.recovery.fee_payment_json",
    "amx_relay.routes.[].authority",
    "amx_relay.routes.[].fee_payment_json",
];

/// Settings that this release reads in another way, so that a file of the old release may not
/// start. [`survey`] names those that a file has.
const CHANGED: [&str; 12] = [
    "data_dir",
    "extends",
    "profile",
    "network.max_frame_bytes",
    "network.max_frame_bytes_block_sync",
    "network.max_frame_bytes_tx_gossip",
    "soracloud_runtime.inrou.portable_vm_uid",
    "soracloud_runtime.inrou.portable_vm_gid",
    "soracloud_runtime.inrou.trusted_guest_manifest_digest_hex",
    "soracloud_runtime.inrou.trusted_guest_content_cid",
    "pipeline.ivm_execution_max_bytes",
    "torii.connect.frame_max_bytes",
];

/// The frame limits that the old release's Taira profile sets, by name and value.
///
/// This release sends larger certificates: its own limit for a consensus message, 32 MiB, does
/// not fit into the frame that these lines allow, and the node stops when it starts. Its Taira
/// profile has no such lines. Each line is removed on its own, and only if it has exactly this
/// value. Another value stays. The last check refuses it if it is too small for the messages of
/// this release, and lets a larger one pass, so two seats can have different limits. The report
/// names each removed line, so that a person can compare the four seats.
const FRAME_LIMITS: [(&str, i64); 3] = [
    ("max_frame_bytes", 23_068_700),
    ("max_frame_bytes_block_sync", 23_068_672),
    ("max_frame_bytes_tx_gossip", 13_631_488),
];

/// What a word of a text is, if it is an address.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
enum Form {
    Old,
    New,
    /// It is damaged, or an address of another network.
    Unreadable,
}

/// The form of a word, or nothing if it is no address.
///
/// The parser of this release reads the checksum of an old address and then names the version in
/// its header. So an old address is told from every other text without an old decoder.
fn form(word: &str) -> Option<Form> {
    if word.chars().count() < SHORTER_THAN_ANY_ADDRESS {
        return None;
    }
    match AccountIdBytes::from_i105_for_discriminant(word, DISCRIMINANT) {
        Ok(_) => Some(Form::New),
        Err(AccountIdBytesError::InvalidNormVersion(1)) => Some(Form::Old),
        // Keys, digests and content names are ASCII. The alphabet of addresses is half kana.
        Err(_) => (!word.is_ascii()).then_some(Form::Unreadable),
    }
}

/// The places of the words of a text: the longest pieces in the alphabet of addresses. So an
/// address is found inside `ADDRESS/name` and inside a JSON text too.
fn words(text: &str) -> Vec<Range<usize>> {
    let in_alphabet = |letter: char| {
        letter.is_ascii_alphanumeric()
            || (!letter.is_ascii() && I105_SYMBOLS.iter().any(|symbol| symbol.starts_with(letter)))
    };
    let mut found: Vec<Range<usize>> = Vec::new();
    let mut inside = false;
    for (start, letter) in text.char_indices() {
        let end = start + letter.len_utf8();
        if !in_alphabet(letter) {
            inside = false;
        } else if let Some(word) = found.last_mut().filter(|_| inside) {
            word.end = end;
        } else {
            found.push(start..end);
            inside = true;
        }
    }
    found
}

/// Whether a text has an address of this form.
fn holds(text: &str, wanted: Form) -> bool {
    words(text)
        .into_iter()
        .any(|word| form(&text[word]) == Some(wanted))
}

/// One value of a file that holds no other value, and the parts of its name.
struct Leaf<'a> {
    /// `[]` is any place in a list.
    path: Vec<&'a str>,
    value: &'a toml::Value,
}

impl Leaf<'_> {
    /// Whether this setting is known to hold an account.
    fn is_account(&self) -> bool {
        ACCOUNTS.iter().any(|known| {
            let mut parts = known.split('.');
            parts.clone().count() == self.path.len()
                && self.path.iter().all(|part| {
                    parts
                        .next()
                        .is_some_and(|known| known == "*" || known == *part)
                })
        })
    }

    /// The name for a message. A part that the operator chose can be anything, so only plain
    /// words are repeated.
    fn name(&self) -> String {
        let mut name = String::new();
        for part in &self.path {
            let plain = part.len() <= 48
                && part.starts_with(|letter: char| letter.is_ascii_lowercase())
                && part
                    .bytes()
                    .all(|byte| matches!(byte, b'a'..=b'z' | b'0'..=b'9' | b'_'));
            if *part != "[]" && !name.is_empty() {
                name.push('.');
            }
            name.push_str(if plain || *part == "[]" { *part } else { "*" });
        }
        name
    }
}

fn collect<'a>(value: &'a toml::Value, path: &mut Vec<&'a str>, found: &mut Vec<Leaf<'a>>) {
    match value {
        toml::Value::Table(table) if !table.is_empty() => {
            for (name, value) in table {
                path.push(name);
                collect(value, path, found);
                path.pop();
            }
        }
        toml::Value::Array(list) if !list.is_empty() => {
            path.push("[]");
            for value in list {
                collect(value, path, found);
            }
            path.pop();
        }
        _ => found.push(Leaf {
            path: path.clone(),
            value,
        }),
    }
}

/// Every value of a file that holds no other value.
fn leaves(table: &toml::Table) -> Vec<Leaf<'_>> {
    let mut found = Vec::new();
    for (name, value) in table {
        collect(value, &mut vec![name.as_str()], &mut found);
    }
    found
}

/// The names of all settings of a file, in a form that a message may repeat.
pub(super) fn setting_names(table: &toml::Table) -> BTreeSet<String> {
    leaves(table).iter().map(Leaf::name).collect()
}

/// The names of the settings that differ between two files, with what happened to each.
pub(super) fn changes(before: &toml::Table, after: &toml::Table) -> Vec<String> {
    let mut values: BTreeMap<String, [Vec<&toml::Value>; 2]> = BTreeMap::new();
    for (file, table) in [before, after].into_iter().enumerate() {
        for leaf in leaves(table) {
            values.entry(leaf.name()).or_default()[file].push(leaf.value);
        }
    }
    values
        .into_iter()
        .filter(|(_, [before, after])| before != after)
        .map(|(name, [before, after])| {
            let what = match (before.is_empty(), after.is_empty()) {
                (true, _) => "added",
                (_, true) => "removed",
                _ => "changed",
            };
            format!("{what} {name}")
        })
        .collect()
}

/// Refuse if there is a name.
fn refuse(why: &str, names: &BTreeSet<String>) -> io::Result<()> {
    if names.is_empty() {
        return Ok(());
    }
    let names: Vec<_> = names.iter().map(String::as_str).collect();
    Err(io::Error::other(format!("{why}: {}", names.join(", "))))
}

/// The converter's table: every account address of the old release with its text in this one.
#[derive(Debug)]
pub(in super::super) struct Addresses {
    digest: [u8; 32],
    new: BTreeMap<String, String>,
    /// The new texts.
    known: BTreeSet<String>,
}

impl Addresses {
    /// # Errors
    /// Refuses a file that the converter did not write, and a table with one address twice.
    pub(in super::super) fn read(path: &Path) -> io::Result<Self> {
        let of_table = about("the address table", path);
        let (folder, name) = locate(path).map_err(&of_table)?;
        let table = folder
            .read_regular_optional(name, TABLE_LIMIT)
            .map_err(&of_table)?
            .ok_or_else(|| refused("the address table is missing"))?;
        Self::parse(utf8(&table)?)
    }

    fn parse(text: &str) -> io::Result<Self> {
        let rows = text
            .strip_prefix(TABLE_HEADER)
            .and_then(|rows| rows.strip_suffix('\n'))
            .ok_or_else(|| refused("the address table is not one that the converter writes"))?;
        let mut new = BTreeMap::new();
        let mut taken = BTreeSet::new();
        for (row, line) in rows.split('\n').enumerate() {
            let columns: Vec<_> = line.split('\t').collect();
            let valid = match columns.as_slice() {
                [old, text, class] => {
                    form(old) == Some(Form::Old)
                        && class_of(text) == Some(*class)
                        && taken.insert(*text)
                        && new.insert((*old).to_owned(), (*text).to_owned()).is_none()
                }
                _ => false,
            };
            if !valid {
                return Err(io::Error::other(format!(
                    "line {} of the address table is not one that the converter writes, or it repeats an address",
                    row + 2
                )));
            }
        }
        Ok(Self {
            digest: Sha256::digest(text).into(),
            new,
            known: taken.into_iter().map(str::to_owned).collect(),
        })
    }

    /// The SHA-256 that the converter prints for this table.
    pub(super) fn digest(&self) -> [u8; 32] {
        self.digest
    }

    /// Whether a text has an address of this release that is not in this table. Nothing refuses
    /// it: it can be right, or a slip of the pen, and only a person can tell.
    pub(in super::super) fn has_stranger(&self, text: &str) -> bool {
        words(text).into_iter().any(|word| {
            let word = &text[word];
            form(word) == Some(Form::New) && !self.known.contains(word)
        })
    }

    /// The names of the settings with such an address.
    pub(super) fn strangers(&self, table: &toml::Table) -> BTreeSet<String> {
        leaves(table)
            .iter()
            .filter(|leaf| {
                let text = leaf.value.as_str();
                text.is_some_and(|text| self.has_stranger(text))
            })
            .map(Leaf::name)
            .collect()
    }

    /// The places of the old addresses of this table in a text, each with its new text.
    fn replacements<'a>(&'a self, text: &str) -> Vec<(Range<usize>, &'a str)> {
        words(text)
            .into_iter()
            .filter_map(|word| {
                let new = self.new.get(&text[word.clone()])?;
                Some((word, new.as_str()))
            })
            .collect()
    }

    fn convert(&self, value: &mut toml::Value) {
        match value {
            toml::Value::String(text) => {
                let places = self.replacements(text);
                if !places.is_empty() {
                    *text = replaced(text, &places).to_string();
                }
            }
            toml::Value::Array(list) => list.iter_mut().for_each(|value| self.convert(value)),
            toml::Value::Table(table) => {
                for (_, value) in table {
                    self.convert(value);
                }
            }
            _ => {}
        }
    }

    /// One lane manifest with the new text of its addresses.
    ///
    /// # Errors
    /// Refuses a file that is no JSON, and one with an address that is not in the table.
    pub(in super::super) fn convert_manifest(&self, text: &str) -> io::Result<String> {
        let new = replaced(text, &self.replacements(text)).to_string();
        let value: norito::json::Value =
            norito::json::from_str(&new).map_err(|_| refused("it is no JSON"))?;
        if json_holds_another_form(&value) {
            return Err(refused(
                "it holds an address that is not in the address table or cannot be read",
            ));
        }
        Ok(new)
    }
}

/// The word that the converter's table has for the class of a new address.
fn class_of(text: &str) -> Option<&'static str> {
    let id = AccountIdBytes::from_i105_for_discriminant(text, DISCRIMINANT).ok()?;
    Some(match id.class() {
        AccountClass::SingleKey => "single",
        AccountClass::Multisig => "multisig",
        AccountClass::Protocol => "protocol",
    })
}

/// Whether a JSON value has an address that this release does not read, also in a name.
fn json_holds_another_form(value: &norito::json::Value) -> bool {
    let another = |text: &str| holds(text, Form::Old) || holds(text, Form::Unreadable);
    match value {
        norito::json::Value::String(text) => another(text),
        norito::json::Value::Array(list) => list.iter().any(json_holds_another_form),
        norito::json::Value::Object(map) => map
            .iter()
            .any(|(name, value)| another(name) || json_holds_another_form(value)),
        _ => false,
    }
}

/// A text with some pieces replaced. The pieces are in order. The size is known up front, so that
/// growing leaves no copy of a key behind.
fn replaced(text: &str, pieces: &[(Range<usize>, &str)]) -> Zeroizing<String> {
    let growth: usize = pieces.iter().map(|(_, new)| new.len()).sum();
    let mut made = Zeroizing::new(String::with_capacity(text.len() + growth));
    let mut copied = 0;
    for (piece, new) in pieces {
        made.push_str(&text[copied..piece.start]);
        made.push_str(new);
        copied = piece.end;
    }
    made.push_str(&text[copied..]);
    made
}

/// The settings with the new text of every old address. Without an old address they stay as they
/// are, and no table is needed.
///
/// # Errors
/// Names every setting with an old address that has no new text, or that stands where no account
/// is expected, or with an address that cannot be read.
pub(in super::super) fn converted(
    table: &toml::Table,
    addresses: Option<&Addresses>,
) -> io::Result<toml::Table> {
    let [mut elsewhere, mut unreadable, mut old, mut unknown]: [BTreeSet<String>; 4] =
        Default::default();
    for leaf in leaves(table) {
        // Nothing here gives a name of a setting another text.
        if leaf
            .path
            .iter()
            .any(|part| holds(part, Form::Old) || holds(part, Form::Unreadable))
        {
            elsewhere.insert(leaf.name());
        }
        let Some(text) = leaf.value.as_str() else {
            continue;
        };
        for word in words(text) {
            let word = &text[word];
            let names = match form(word) {
                Some(Form::Old) if !leaf.is_account() => &mut elsewhere,
                Some(Form::Old) => match addresses {
                    None => &mut old,
                    Some(addresses) if !addresses.new.contains_key(word) => &mut unknown,
                    Some(_) => continue,
                },
                Some(Form::Unreadable) => &mut unreadable,
                // A piece of a damaged address.
                None if leaf.is_account() && !word.is_ascii() => &mut unreadable,
                Some(Form::New) | None => continue,
            };
            names.insert(leaf.name());
        }
    }
    refuse(
        "an address of the old release stands where no account is expected",
        &elsewhere,
    )?;
    refuse(
        "an address is damaged or belongs to another network",
        &unreadable,
    )?;
    refuse(
        "accounts are in the form of the old release; name the converter's table with --addresses",
        &old,
    )?;
    refuse(
        "the address table does not have the account in this setting",
        &unknown,
    )?;
    let mut table = table.clone();
    if let Some(addresses) = addresses {
        for (_, value) in &mut table {
            addresses.convert(value);
        }
    }
    Ok(table)
}

/// Where the strings of a file stand, with their quotes. A comment holds none.
fn strings(text: &[u8]) -> Option<Vec<Range<usize>>> {
    let mut found = Vec::new();
    let mut at = 0;
    while let Some(byte) = text.get(at) {
        match byte {
            b'"' | b'\'' => {
                let end = at + string_length(&text[at..])?;
                found.push(at..end);
                at = end;
            }
            b'#' => {
                let rest = &text[at..];
                at += rest
                    .iter()
                    .position(|byte| *byte == b'\n')
                    .unwrap_or(rest.len());
            }
            _ => at += 1,
        }
    }
    Some(found)
}

/// The text of a seat's file as this release needs it: the new text of every old address, and
/// without the frame limits of the old profile. Every other byte stays, comments included.
///
/// # Errors
/// As [`converted`], and if the two texts differ in anything else when the TOML parser reads them.
/// An address that is written with escapes ends here.
pub(super) fn renewed(text: &str, addresses: Option<&Addresses>) -> io::Result<Zeroizing<String>> {
    let unreadable = || refused("a line of the file cannot be read");
    let mut expected = converted(&parse(text)?, addresses)?;
    let mut pieces = Vec::new();
    if let Some(addresses) = addresses {
        for string in strings(text.as_bytes()).ok_or_else(unreadable)? {
            for (word, new) in addresses.replacements(&text[string.clone()]) {
                pieces.push((string.start + word.start..string.start + word.end, new));
            }
        }
    }
    let lines = statements(text)?;
    if let Some(network) = expected
        .get_mut("network")
        .and_then(toml::Value::as_table_mut)
    {
        for (name, limit) in FRAME_LIMITS {
            let line = lines.iter().find(|line| {
                [line.table.as_slice(), line.setting.as_slice()].concat() == ["network", name]
            });
            if let Some(line) = line
                && network.get(name).and_then(toml::Value::as_integer) == Some(limit)
            {
                network.remove(name);
                pieces.push((line.lines.clone(), ""));
            }
        }
    }
    pieces.sort_by_key(|(piece, _)| piece.start);
    let new = replaced(text, &pieces);
    if parse(&new)? != expected {
        return Err(refused(
            "an address cannot be replaced in the text without changing another setting; it may be written with escapes",
        ));
    }
    Ok(new)
}

/// The names of the settings that name files with accounts of their own, if the node reads these
/// files. No command converts them.
pub(super) fn unconverted(table: &toml::Table) -> BTreeSet<String> {
    let compliance = table
        .get("nexus")
        .and_then(|nexus| nexus.get("compliance"))
        .and_then(|compliance| compliance.get("enabled"))
        .and_then(toml::Value::as_bool);
    leaves(table)
        .iter()
        .map(Leaf::name)
        .filter(|name| match name.as_str() {
            "nexus.compliance.policy_dir" => compliance == Some(true),
            "amx_relay.routes[].account_config" => true,
            _ => false,
        })
        .collect()
}

/// The names of the settings of a file that hold an account, each with the form of the account.
/// `other` is a setting for an account without an address, `unlisted` an address in a setting
/// that is not known to hold one, and `changed` a setting that this release reads in another way.
/// `not-converted` is a setting that names files with accounts: see [`unconverted`].
pub(in super::super) fn survey(table: &toml::Table) -> String {
    let mut lines = BTreeSet::new();
    for leaf in leaves(table) {
        let text = leaf.value.as_str().unwrap_or_default();
        let forms: BTreeSet<_> = words(text)
            .into_iter()
            .filter_map(|word| form(&text[word]))
            .collect();
        let name = leaf.name();
        for form in &forms {
            let form = match form {
                _ if !leaf.is_account() => "unlisted",
                Form::Old => "old",
                Form::New => "new",
                Form::Unreadable => "unreadable",
            };
            lines.insert(format!("{form} {name}\n"));
        }
        if forms.is_empty() && leaf.is_account() {
            lines.insert(format!("other {name}\n"));
        }
        if CHANGED.contains(&name.as_str()) {
            lines.insert(format!("changed {name}\n"));
        }
    }
    for name in unconverted(table) {
        lines.insert(format!("not-converted {name}\n"));
    }
    let lines: String = lines.into_iter().collect();
    format!("{SURVEY_HEADER}\n{lines}")
}

/// Every old address in the values of a file, for the converter.
pub(in super::super) fn old_addresses(table: &toml::Table) -> BTreeSet<String> {
    let mut found = BTreeSet::new();
    for leaf in leaves(table) {
        found.extend(leaf.value.as_str().into_iter().flat_map(old_words));
    }
    found
}

/// Every old address in a text.
pub(in super::super) fn old_words(text: &str) -> Vec<String> {
    words(text)
        .into_iter()
        .filter(|word| form(&text[word.clone()]) == Some(Form::Old))
        .map(|word| text[word].to_owned())
        .collect()
}

/// The lane manifests of a folder: the files that the node reads there, by name. A file that is
/// a link, too large or no text has no content here.
///
/// # Errors
/// The folder cannot be listed, or a name is no text.
pub(in super::super) fn manifests(folder: &Path) -> io::Result<BTreeMap<String, Option<String>>> {
    let mut found = BTreeMap::new();
    for entry in fs::read_dir(folder)? {
        let entry = entry?;
        let name = entry
            .file_name()
            .into_string()
            .map_err(|_| refused("a file has a name that is no text"))?;
        if Path::new(&name)
            .extension()
            .is_none_or(|kind| kind != "json")
        {
            continue;
        }
        let small = entry.metadata().is_ok_and(|file| {
            file.is_file() && usize::try_from(file.len()).is_ok_and(|size| size <= MANIFEST_LIMIT)
        });
        let text = small
            .then(|| fs::read_to_string(entry.path()).ok())
            .flatten();
        found.insert(name, text);
    }
    Ok(found)
}

#[cfg(test)]
#[path = "seat_config_accounts_tests.rs"]
mod tests;
