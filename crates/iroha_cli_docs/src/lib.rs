//! Markdown documentation for the declared command surfaces of Iroha native CLIs.
//!
//! The renderer consumes a command tree. It records declared argument identities before
//! building each command from the root downward, so inherited visibility policies take effect
//! without adding generated or inherited arguments to the documentation. Command subtrees are
//! never cloned. Hidden commands, arguments, defaults and possible values are omitted from
//! generated content; explicitly authored help prose and custom usage are preserved.

use std::{fmt::Write as _, io};

use clap::{Arg, ArgAction, Command, Id, builder::StyledStr};

/// Render the declared command tree as Markdown.
///
/// Help descriptions retain their author-provided Markdown. Names, aliases and values are
/// quoted as code; names used in links are reduced to heading anchors. The command is consumed
/// because Clap builds its usage in place.
///
/// For commands with hidden arguments, inferred usage shows visible required declarations and
/// groups without expanding cross-argument requirements. This prevents a visible argument's
/// dependency from revealing a hidden argument. Explicitly authored usage and help are retained.
#[must_use]
pub fn render_markdown(mut command: Command) -> String {
    let mut out = String::new();
    if command.is_hide_set() {
        return out;
    }
    let name = canonical_name(&command);
    out.push_str("# Command-Line Help for ");
    code(&mut out, name);
    out.push_str("\n\nThis document contains the help content for the ");
    code(&mut out, name);
    out.push_str(" command-line program.\n\n**Command Overview:**\n\n");
    let mut declared = DeclaredCommand::capture(&command, &mut Vec::new(), Some(&mut out));
    out.push('\n');
    declared.prepare(&mut command);
    sections(&command, &declared, &mut Vec::new(), &mut out);
    out.truncate(out.trim_end_matches('\n').len());
    out.push('\n');
    out
}

/// Write Markdown to an output stream without allocating a second complete document.
///
/// # Errors
/// Returns the output stream's first write error.
pub fn write_markdown(command: Command, output: &mut impl io::Write) -> io::Result<()> {
    output.write_all(render_markdown(command).as_bytes())
}

struct DeclaredCommand {
    name: String,
    source_name: String,
    usage: String,
    arguments: Vec<(Id, bool)>,
    children: Vec<Self>,
}

impl DeclaredCommand {
    // Write the overview from the same declarations as the section headings,
    // before Clap adds generated names and inherited arguments.
    fn capture<'a>(
        command: &'a Command,
        path: &mut Vec<&'a str>,
        overview: Option<&mut String>,
    ) -> Self {
        let name = canonical_name(command);
        path.push(name);
        let mut overview = overview.filter(|_| !command.is_hide_set());
        if let Some(out) = overview.as_deref_mut() {
            overview_entry(out, path);
        }
        let children = command
            .get_subcommands()
            .map(|child| Self::capture(child, path, overview.as_deref_mut()))
            .collect();
        path.pop();
        Self {
            name: name.to_owned(),
            source_name: command.get_name().to_owned(),
            usage: String::new(),
            arguments: command
                .get_arguments()
                .map(|arg| (arg.get_id().clone(), !arg.get_default_values().is_empty()))
                .collect(),
            children,
        }
    }

    fn prepare(&mut self, command: &mut Command) {
        if command.is_hide_set() {
            return;
        }
        // Build parents first for inherited visibility. Each command has its own
        // section, so never let Clap flatten children into a parent's usage.
        *command = std::mem::take(command).flatten_help(false);
        self.usage = command.render_usage().to_string();
        if command.get_overridden_usage().is_none() && command.get_arguments().any(Arg::is_hide_set)
        {
            self.usage = visible_usage(command);
        }
        for source in &mut self.children {
            if let Some(child) = command.find_subcommand_mut(&source.source_name) {
                source.prepare(child);
            }
        }
    }

    fn arguments<'a>(&'a self, command: &'a Command) -> impl Iterator<Item = (&'a Arg, bool)> {
        self.arguments.iter().filter_map(move |(id, has_default)| {
            command
                .get_arguments()
                .find(|arg| arg.get_id() == id)
                .filter(|arg| !arg.is_hide_set())
                .map(|arg| (arg, *has_default))
        })
    }
}

fn canonical_name(command: &Command) -> &str {
    command
        .get_display_name()
        .or_else(|| command.get_bin_name())
        .unwrap_or_else(|| command.get_name())
}

fn overview_entry(out: &mut String, path: &[&str]) {
    out.push_str("* [");
    path_code(out, path);
    out.push_str("↴](#");
    for (index, name) in path.iter().enumerate() {
        if index != 0 {
            out.push('-');
        }
        for ch in name.chars().flat_map(char::to_lowercase) {
            if ch.is_alphanumeric() || matches!(ch, '-' | '_') {
                out.push(ch);
            } else if ch.is_whitespace() {
                out.push('-');
            }
        }
    }
    out.push_str(")\n");
}

fn sections<'a>(
    command: &Command,
    declared: &'a DeclaredCommand,
    path: &mut Vec<&'a str>,
    out: &mut String,
) {
    if command.is_hide_set() {
        return;
    }
    out.push_str("## ");
    path.push(&declared.name);
    path_code(out, path);
    out.push_str("\n\n");
    paragraph(
        out,
        command.get_long_about().or_else(|| command.get_about()),
    );
    paragraph(
        out,
        command
            .get_before_long_help()
            .or_else(|| command.get_before_help()),
    );
    out.push_str("**Usage:** ");
    let local = declared
        .usage
        .strip_prefix("Usage: ")
        .unwrap_or(&declared.usage);
    let parents = &path[..path.len() - 1];
    let prefix = parents.join(" ");
    if prefix.is_empty() {
        code(out, local);
    } else {
        path_code(out, &[&prefix, local]);
    }
    out.push_str("\n\n");
    let mut aliases = command.get_visible_aliases();
    if let Some(first) = aliases.next() {
        let mut rest = aliases.peekable();
        out.push_str(if rest.peek().is_some() {
            "**Command Aliases:** "
        } else {
            "**Command Alias:** "
        });
        code_list(out, std::iter::once(first).chain(rest));
        out.push_str("\n\n");
    }
    paragraph(
        out,
        command
            .get_after_long_help()
            .or_else(|| command.get_after_help()),
    );
    let children: Vec<_> = declared
        .children
        .iter()
        .filter_map(|child| {
            command
                .find_subcommand(&child.source_name)
                .filter(|command| !command.is_hide_set())
                .map(|command| (command, child))
        })
        .collect();
    if !children.is_empty() {
        out.push_str("###### **Subcommands:**\n\n");
        for (child, source) in &children {
            out.push_str("* ");
            code(out, &source.name);
            out.push_str(" — ");
            if let Some(about) = child.get_about() {
                write!(out, "{about}").unwrap();
            }
            out.push('\n');
        }
        out.push('\n');
    }
    let (arguments, options): (Vec<_>, Vec<_>) = declared
        .arguments(command)
        .partition(|(arg, _)| arg.is_positional());
    for (heading, entries) in [("Arguments", arguments), ("Options", options)] {
        if !entries.is_empty() {
            writeln!(out, "###### **{heading}:**\n").unwrap();
            for (arg, has_default) in entries {
                argument(out, arg, has_default);
            }
            out.push('\n');
        }
    }
    out.push_str("\n\n");
    for (child, source) in children {
        sections(child, source, path, out);
    }
    path.pop();
}

fn visible_usage(command: &mut Command) -> String {
    let hidden: Vec<Id> = command
        .get_arguments()
        .filter(|arg| arg.is_hide_set())
        .map(|arg| arg.get_id().clone())
        .collect();
    let groups: Vec<_> = command
        .get_groups()
        .map(|group| {
            let members: Vec<_> = group
                .get_args()
                .filter(|id| !hidden.contains(id))
                .cloned()
                .collect();
            let required = group.is_required_set() && !members.is_empty();
            (group.get_id().clone(), members, required)
        })
        .collect();
    // This is a usage-only projection of an already built command. Keep all IDs present so
    // conditional references remain valid, but never expand `requires` into hidden names.
    // Parsing uses the caller's original factory and is unaffected by the consumed document tree.
    let mut projection = std::mem::take(command).mut_args(|arg| {
        let arg = arg.requires(clap::builder::Resettable::Reset);
        if arg.is_hide_set() {
            arg.required(false).group(clap::builder::Resettable::Reset)
        } else {
            arg
        }
    });
    for (id, members, required) in groups {
        projection = projection.mut_group(id, |group| {
            group
                .arg(clap::builder::Resettable::Reset)
                .args(members)
                .required(required)
                .requires(clap::builder::Resettable::Reset)
        });
    }
    *command = projection;
    command.render_usage().to_string()
}

fn paragraph(out: &mut String, text: Option<&StyledStr>) {
    if let Some(text) = text {
        writeln!(out, "{text}\n").unwrap();
    }
}

fn argument(out: &mut String, arg: &Arg, has_declared_default: bool) {
    out.push_str("* ");
    let mut spelling = String::new();
    if let Some(short) = arg.get_short() {
        write!(spelling, "-{short}").unwrap();
        if arg.get_long().is_some() {
            code(out, &spelling);
            out.push_str(", ");
            spelling.clear();
        }
    }
    if let Some(long) = arg.get_long() {
        write!(spelling, "--{long}").unwrap();
    }
    if arg.is_positional() || arg.get_action().takes_values() {
        if !spelling.is_empty() {
            spelling.push(' ');
        }
        if let Some(names) = arg.get_value_names().filter(|names| !names.is_empty()) {
            for (index, name) in names.iter().enumerate() {
                if index != 0 {
                    spelling.push(' ');
                }
                write!(spelling, "<{name}>").unwrap();
            }
        } else {
            write!(spelling, "<{}>", arg.get_id().as_str().to_ascii_uppercase()).unwrap();
        }
    }
    code(out, &spelling);
    if let Some(aliases) = arg
        .get_visible_aliases()
        .filter(|aliases| !aliases.is_empty())
    {
        out.push_str(if aliases.len() == 1 {
            " [alias: "
        } else {
            " [aliases: "
        });
        code_list(out, aliases.into_iter());
        out.push(']');
    }
    if let Some(help) = arg.get_long_help() {
        indented_help(out, &help.to_string());
    } else if let Some(help) = arg.get_help() {
        writeln!(out, " — {help}").unwrap();
    } else {
        out.push('\n');
    }
    let defaults = arg.get_default_values();
    if has_declared_default && !arg.is_hide_default_value_set() && !defaults.is_empty() {
        out.push_str(if defaults.len() == 1 {
            "\n  Default value: "
        } else {
            "\n  Default values: "
        });
        code_list(out, defaults.iter().map(|value| value.to_string_lossy()));
        out.push('\n');
    }
    if arg.is_hide_possible_values_set()
        || matches!(arg.get_action(), ArgAction::SetTrue | ArgAction::SetFalse)
    {
        return;
    }
    let values = arg.get_possible_values();
    let visible = || values.iter().filter(|value| !value.is_hide_set());
    if visible().next().is_none() {
        return;
    }
    if visible().any(|value| value.get_help().is_some()) {
        out.push_str("\n  Possible values:\n");
        for value in visible() {
            out.push_str("  - ");
            code(out, value.get_name());
            if let Some(help) = value.get_help() {
                write!(out, ":\n    {help}").unwrap();
            }
            out.push('\n');
        }
        out.push('\n');
    } else {
        out.push_str("\n  Possible values: ");
        code_list(out, visible().map(|value| value.get_name()));
        out.push_str("\n\n");
    }
}

fn indented_help(out: &mut String, help: &str) {
    let mut first = true;
    if help.is_empty() {
        out.push('\n');
    }
    for line in help.lines() {
        if !line.is_empty() {
            out.push_str(if first { " — " } else { "   " });
            out.push_str(line);
            first = false;
        }
        out.push('\n');
    }
}

fn code_list(out: &mut String, values: impl Iterator<Item = impl AsRef<str>>) {
    for (index, value) in values.enumerate() {
        if index != 0 {
            out.push_str(", ");
        }
        code(out, value.as_ref());
    }
}

fn code(out: &mut String, text: &str) {
    path_code(out, &[text]);
}

fn path_code(out: &mut String, parts: &[&str]) {
    // A longer delimiter prevents source-defined names/defaults from breaking out of code.
    // Newlines cannot become Markdown structure inside a code span.
    let fence = parts
        .iter()
        .flat_map(|part| part.split(|ch| ch != '`'))
        .map(str::len)
        .max()
        .unwrap_or(0)
        + 1;
    let padding = parts
        .first()
        .is_some_and(|part| part.starts_with(['`', ' ']))
        || parts.last().is_some_and(|part| part.ends_with(['`', ' ']));
    out.extend(std::iter::repeat_n('`', fence));
    if padding {
        out.push(' ');
    }
    for (index, part) in parts.iter().enumerate() {
        if index != 0 {
            out.push(' ');
        }
        if part.contains(['\r', '\n']) {
            out.extend(
                part.chars()
                    .map(|ch| if matches!(ch, '\r' | '\n') { ' ' } else { ch }),
            );
        } else {
            out.push_str(part);
        }
    }
    if padding {
        out.push(' ');
    }
    out.extend(std::iter::repeat_n('`', fence));
}

#[cfg(test)]
mod tests;
