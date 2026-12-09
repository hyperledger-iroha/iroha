//! DA Merkle roots with unchanged promotion of an unpaired child.

/// Reduce in wire order using logarithmic stack space and no heap storage for tree levels.
pub(super) fn root<T, H>(
    leaves: &[T],
    leaf: impl Fn(&T) -> H,
    parent: impl Fn(&H, &H) -> H,
) -> Option<H> {
    fn subtree<T, H>(leaves: &[T], leaf: &impl Fn(&T) -> H, parent: &impl Fn(&H, &H) -> H) -> H {
        if let [only] = leaves {
            return leaf(only);
        }
        // The left subtree is complete. Promoting the unpaired right subtree through
        // any missing levels leaves its root unchanged. Both halves are nonempty.
        let split = leaves.len().div_ceil(2).next_power_of_two();
        let (left, right) = leaves.split_at(split);
        parent(&subtree(left, leaf, parent), &subtree(right, leaf, parent))
    }
    (!leaves.is_empty()).then(|| subtree(leaves, &leaf, &parent))
}

#[cfg(test)]
mod tests {
    use super::root;
    use std::cell::Cell;

    #[test]
    fn roots_preserve_the_complete_ordered_tree_at_power_of_two_boundaries() {
        let leaves: Vec<_> = (0..=257_u16).collect();
        for count in 0..=leaves.len() {
            // A fully parenthesized expression distinguishes every leaf and tree shape.
            let mut layer: Vec<_> = leaves[..count].iter().map(u16::to_string).collect();
            while layer.len() > 1 {
                layer = layer
                    .chunks(2)
                    .map(|pair| match pair {
                        [left, right] => format!("({left},{right})"),
                        [only] => only.clone(),
                        _ => unreachable!(),
                    })
                    .collect();
            }
            let leaf_calls = Cell::new(0);
            let parent_calls = Cell::new(0);
            let actual = root(
                &leaves[..count],
                |leaf| {
                    leaf_calls.set(leaf_calls.get() + 1);
                    leaf.to_string()
                },
                |left, right| {
                    parent_calls.set(parent_calls.get() + 1);
                    format!("({left},{right})")
                },
            );
            assert_eq!(actual, layer.pop(), "leaf count {count}");
            assert_eq!(leaf_calls.get(), count);
            assert_eq!(parent_calls.get(), count.saturating_sub(1));
        }
    }
}
