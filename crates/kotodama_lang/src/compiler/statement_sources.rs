//! Source-only statement provenance, detached before physical code generation.

use super::*;
use crate::source::{SourceId, SourceRange};

/// Exact source site for one emitted instruction interval.
pub(super) struct Seed {
    pub function_name: String,
    pub source: SourceRange,
    pub start: usize,
    pub end: usize,
}

/// Start of a source location or generated-code gap, measured in executable IR operations.
struct Run {
    position: usize,
    source: Option<SourceRange>,
}

/// Source runs for each original block, retained separately from the executable IR.
pub(super) struct Sources {
    runs: Vec<Run>,
    blocks: BTreeMap<(usize, ir::Label), std::ops::Range<usize>>,
    declarations: BTreeMap<SourceId, BTreeMap<u32, (u32, String)>>,
}

impl Sources {
    pub fn take(program: &mut ir::Program, typed: &TypedProgram) -> Self {
        let mut runs = Vec::<Run>::new();
        let mut blocks = BTreeMap::new();
        for (index, function) in program.functions.iter_mut().enumerate() {
            for block in &mut function.blocks {
                let first = runs.len();
                let mut position = 0;
                block.instrs.retain(|instruction| {
                    if let Instr::Source(source) = instruction {
                        // Consecutive markers describe the same operation (or the terminator).
                        // Only the last marker can establish a change from the preceding run.
                        if runs[first..]
                            .last()
                            .is_some_and(|run| run.position == position)
                        {
                            runs.pop();
                        }
                        if runs[first..].last().and_then(|run| run.source) != *source {
                            runs.push(Run {
                                position,
                                source: *source,
                            });
                        }
                        return false;
                    }
                    position += 1;
                    true
                });
                if runs.len() > first {
                    blocks.insert((index, block.label), first..runs.len());
                }
            }
        }
        let mut declarations = BTreeMap::<SourceId, BTreeMap<u32, (u32, String)>>::new();
        for item in &typed.items {
            let TypedItem::Function(function) = item;
            if let Some(source) = function.source {
                declarations.entry(source.source).or_default().insert(
                    source.range.start,
                    (source.range.end, function.name.clone()),
                );
            }
        }
        Self {
            runs,
            blocks,
            declarations,
        }
    }

    pub fn block<'a>(&'a self, index: usize, label: ir::Label, function: &'a str) -> Cursor<'a> {
        Cursor {
            sources: self,
            remaining: self
                .blocks
                .get(&(index, label))
                .map_or(&[], |range| &self.runs[range.clone()]),
            function,
            active: None,
        }
    }
}

/// The emitter visits each block's operation and terminator positions in increasing order.
pub(super) struct Cursor<'a> {
    sources: &'a Sources,
    remaining: &'a [Run],
    function: &'a str,
    active: Option<(SourceRange, &'a str)>,
}

impl<'a> Cursor<'a> {
    fn site_at(&mut self, position: usize) -> Option<(SourceRange, &'a str)> {
        let mut last = None;
        while let Some((run, rest)) = self.remaining.split_first()
            && run.position <= position
        {
            self.remaining = rest;
            last = Some(run);
        }
        if let Some(run) = last {
            self.active = run.source.map(|source| {
                let name = self
                    .sources
                    .declarations
                    .get(&source.source)
                    .and_then(|functions| functions.range(..=source.range.start).next_back())
                    .filter(|(_, (end, _))| source.range.end <= *end)
                    .map_or(self.function, |(_, (_, name))| name.as_str());
                (source, name)
            });
        }
        self.active
    }

    pub fn record(&mut self, seeds: &mut Vec<Seed>, position: usize, start: usize, end: usize) {
        if start == end {
            return;
        }
        let Some((source, function_name)) = self.site_at(position) else {
            return;
        };
        if let Some(previous) = seeds.last_mut()
            && previous.source == source
            && previous.function_name == function_name
            && previous.end == start
        {
            previous.end = end;
        } else {
            seeds.push(Seed {
                function_name: function_name.to_owned(),
                source,
                start,
                end,
            });
        }
    }
}

/// Partition every emitted function into statement intervals and generated-code gaps.
pub(super) fn map_intervals<T>(
    functions: &[EmbeddedSourceMapEntryV1],
    statements: &[EmbeddedSourceMapEntryV1],
    mut project: impl FnMut(&EmbeddedSourceMapEntryV1, std::ops::Range<u64>) -> T,
) -> Vec<T> {
    let mut entries = Vec::new();
    let mut statements = statements.iter().peekable();
    for function in functions {
        let mut cursor = function.pc_start;
        while let Some(statement) = statements.peek()
            && statement.pc_start < function.pc_end
        {
            let statement = statements.next().expect("peeked statement");
            debug_assert!(cursor <= statement.pc_start && statement.pc_end <= function.pc_end);
            if cursor < statement.pc_start {
                entries.push(project(function, cursor..statement.pc_start));
            }
            entries.push(project(statement, statement.pc_start..statement.pc_end));
            cursor = statement.pc_end;
        }
        if cursor < function.pc_end {
            entries.push(project(function, cursor..function.pc_end));
        }
    }
    entries
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::source::TextRange;

    #[test]
    fn block_cursor_matches_dense_locations_including_skipped_positions() {
        let parsed = crate::parser::parse(
            "seiyaku Origins { view fn helper() authorize(anyone) -> bool { return true; } }",
        )
        .unwrap();
        let mut typed = crate::semantic::analyze(&parsed).unwrap();
        let TypedItem::Function(helper) = &mut typed.items[0];
        let range = |start, end| SourceRange::new(SourceId(7), TextRange::new(start, end));
        helper.source = Some(range(10, 20));
        let inlined = Some(range(12, 15));
        let outside = Some(range(18, 22));
        let op = || Instr::Const {
            dest: ir::Temp(0),
            value: 1,
        };
        let mut long = vec![op(), Instr::Source(outside), Instr::Source(inlined), op()];
        long.extend([Instr::Source(None), Instr::Source(inlined)]);
        long.extend((0..256).map(|_| op()));
        long.extend([
            Instr::Source(None),
            op(),
            Instr::Source(outside),
            op(),
            Instr::Source(None),
            Instr::Source(inlined),
        ]);
        let block = |label, instrs| ir::BasicBlock {
            label: ir::Label(label),
            instrs,
            terminator: Terminator::Return(None),
        };
        let mut program = ir::Program {
            functions: vec![ir::Function {
                name: "caller".into(),
                params: vec![],
                entry: ir::Label(8),
                location: crate::ast::SourceLocation { line: 1, column: 1 },
                blocks: vec![
                    block(8, long),
                    block(3, vec![Instr::Source(outside), op(), Instr::Source(None)]),
                    block(
                        5,
                        vec![
                            Instr::Source(outside),
                            Instr::Source(None),
                            Instr::Source(inlined),
                        ],
                    ),
                    block(7, vec![]),
                ],
            }],
        };
        // Expand the original marker stream at every executable position, including the terminator.
        let dense = program.functions[0]
            .blocks
            .iter()
            .map(|block| {
                let mut current = None;
                let mut sites = Vec::new();
                for instruction in &block.instrs {
                    if let Instr::Source(source) = instruction {
                        current = *source;
                    } else {
                        sites.push(current);
                    }
                }
                sites.push(current);
                sites
            })
            .collect::<Vec<_>>();
        let sources = Sources::take(&mut program, &typed);
        assert_eq!(sources.blocks[&(0, ir::Label(8))].len(), 4);
        // Layout can reorder blocks or introduce a jump-only block.
        assert!(
            sources
                .block(0, ir::Label(99), "caller")
                .site_at(0)
                .is_none()
        );
        for (block, sites) in program.functions[0].blocks.iter().zip(dense).rev() {
            assert_eq!(block.instrs.len() + 1, sites.len());
            assert!(
                block
                    .instrs
                    .iter()
                    .all(|instr| matches!(instr, Instr::Const { .. }))
            );
            for stride in [1, 37] {
                let mut cursor = sources.block(0, block.label, "caller");
                for (position, source) in sites.iter().enumerate() {
                    if position.is_multiple_of(stride) || position + 1 == sites.len() {
                        let expected = source.map(|site| {
                            let owner = if Some(site) == inlined {
                                "helper"
                            } else {
                                "caller"
                            };
                            (site, owner)
                        });
                        assert_eq!(
                            cursor.site_at(position),
                            expected,
                            "{:?} at {position}",
                            block.label
                        );
                    }
                }
            }
        }
    }

    #[test]
    fn sidecar_keeps_statement_start_kind_at_collapsed_intervals() {
        let entry = |name: &str, start, end| EmbeddedSourceMapEntryV1 {
            function_name: name.to_owned(),
            pc_start: start,
            pc_end: end,
            source: EmbeddedSourceLocation {
                source_path: None,
                source_id: 0,
                byte_start: 0,
                byte_end: 1,
                line: 1,
                column: 1,
            },
        };
        let report = CompileReport {
            artifact_hash: iroha_crypto::Hash::new(b"collapsed statement"),
            source_map: vec![entry("first", 0, 16), entry("second", 16, 20)],
            statement_map: vec![entry("helper", 4, 4), entry("helper", 8, 12)],
            budget_report: vec![],
            access_hint_diagnostics: AccessHintDiagnostics::default(),
        };
        let expected = [
            (0, 4, "first", "function"),
            (4, 4, "helper", "statement"),
            (4, 8, "first", "statement"),
            (8, 12, "helper", "statement"),
            (12, 16, "first", "function"),
            (16, 20, "second", "function"),
        ];
        let json = json::parse_value(&report.render_source_map_json().unwrap()).unwrap();
        let rows = json["entries"].as_array().unwrap();
        let locations = report.symbolized_source_map();
        assert_eq!(rows.len(), expected.len());
        assert_eq!(locations.len(), expected.len());
        for ((row, location), (start, end, name, kind)) in rows.iter().zip(locations).zip(expected)
        {
            assert_eq!((location.pc_start, location.pc_end), (start, end));
            assert_eq!(location.function_name, name);
            assert_eq!(row["pc_start"].as_u64(), Some(start));
            assert_eq!(row["pc_end"].as_u64(), Some(end));
            assert_eq!(row["function_name"].as_str(), Some(name));
            assert_eq!(row["source_kind"].as_str(), Some(kind));
        }
    }

    #[test]
    fn statement_locations_survive_inlining_and_do_not_change_artifact_bytes() {
        let source = r#"seiyaku StatementLocations {
    fn plus(int value) -> int {
        let shifted = value + 1;
        return shifted;
    }
    view fn inspect(int value) authorize(anyone) -> int {
        let first = plus(value: value);
        return first * 2;
    }
}"#;
        let compiler = Compiler::new_c10();
        let (artifact, _, report) = compiler
            .compile_source_with_manifest_and_report(source)
            .unwrap();
        let shifted_source = source.replace("        let shifted", "\n\n        let shifted");
        let (shifted_artifact, _, shifted_report) = compiler
            .compile_source_with_manifest_and_report(&shifted_source)
            .unwrap();
        assert_eq!(
            artifact, shifted_artifact,
            "debug locations cannot influence executable bytes"
        );
        assert!(!report.statement_map.is_empty());
        let helper = report
            .statement_map
            .iter()
            .find(|entry| entry.function_name == "plus" && entry.source.line == 3)
            .expect("inlined helper operations retain their original statement");
        let moved = shifted_report
            .statement_map
            .iter()
            .find(|entry| entry.pc_start == helper.pc_start)
            .unwrap();
        assert_eq!(moved.source.line, 5);
        assert!(
            report
                .statement_map
                .iter()
                .any(|entry| entry.function_name == "inspect" && entry.source.line == 8)
        );
        let entries = report.symbolized_source_map();
        assert!(
            entries
                .windows(2)
                .all(|pair| pair[0].pc_end == pair[1].pc_start)
        );
        assert_eq!(
            entries.first().unwrap().pc_start,
            report.source_map.first().unwrap().pc_start
        );
        assert_eq!(
            entries.last().unwrap().pc_end,
            report.source_map.last().unwrap().pc_end
        );
        for entry in entries {
            assert!(entry.pc_start < entry.pc_end);
        }
        let sidecar = json::parse_value(&report.render_source_map_json().unwrap()).unwrap();
        let encoded = sidecar
            .get("entries")
            .and_then(json::Value::as_array)
            .unwrap();
        assert!(encoded.iter().any(
            |entry| entry.get("function_name").and_then(json::Value::as_str) == Some("plus")
                && entry.get("line").and_then(json::Value::as_u64) == Some(3)
        ));
    }
}
