//! Check that the generated syscall table keeps each value in its column.

#[test]
fn syscalls_markdown_has_gas_column_and_no_dash_values() {
    let md = ivm::syscalls::render_syscalls_markdown_table();
    // Must have header columns including Gas
    let header = md.lines().next().expect("non-empty");
    assert!(header.contains("| Gas |"), "header must contain Gas column");
    let mut dashed = Vec::new();
    for line in md.lines() {
        if !line.starts_with('|') || line.starts_with("|---") || line.starts_with("| Number ") {
            continue;
        }
        assert_eq!(line.matches('|').count(), 6, "broken Markdown row: {line}");
        let gas = line.trim_end_matches('|').rsplit('|').next().map(str::trim);
        if matches!(gas, Some("-" | "") | None) {
            dashed.push(line.to_string());
        }
    }
    assert!(
        dashed.is_empty(),
        "all generated ABI rows must name a gas asset: {}",
        dashed.join("; ")
    );
}

#[test]
fn syscalls_markdown_preserves_operators_and_generic_types_in_argument_and_return_cells() {
    let table = ivm::syscalls::render_syscalls_markdown_table();
    assert!(table.contains("r13=&Blob(ciphertext &#124;&#124; tag16) |"));
    assert!(table.contains("| r10=private:&Int&#124;&Decimal&#124;&Quantity |"));
    assert!(table.contains("| r10=&PointerType&lt;T&gt; |"));
    assert!(table.contains("| r10=Option&lt;Name&gt; sum handle |"));
}
