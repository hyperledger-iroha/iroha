#[test]
fn reference_counts_are_ordered_and_count_every_repetition() {
    let path = Path::new("refcount-test-index");
    let digest = |value: u8| [value; 32];
    let counted = counted_refcounts([9, 2, 9, 5, 2, 9].into_iter().map(digest).collect(), path)
        .expect("count references");
    assert_eq!(
        counted,
        [(2, 2), (5, 1), (9, 3)].map(|(value, count)| ChunkRefcountEntry {
            digest: digest(value),
            count,
        })
    );
    assert!(
        counted_refcounts(Vec::new(), path)
            .expect("empty")
            .is_empty()
    );
}
