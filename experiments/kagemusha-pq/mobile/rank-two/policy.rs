//! Count fields of the current Norito statement over sequential wallet histories.
//! No commitments, signatures, proofs, transaction bytes or timing data are generated.
use norito::core::{Header, varint_len_prefix_len};

const WALLETS: usize = 4;
const EVENTS: usize = 8;
const PREFIX: usize = 216 + 368 + 3 * 32 + (59 + 15) * 16;
const MAX_TERMINAL: usize = 2712;

fn field(n: usize) -> usize {
    varint_len_prefix_len(n) + n
}

fn vector(n: usize) -> usize {
    field(8 + n)
}

fn sizes(heads: usize, terminal: usize) -> (usize, usize, usize) {
    let marker = b"KP/RANKTWO".len();
    let opening = Header::SIZE + field(1) + vector(PREFIX + terminal);
    let common = Header::SIZE + field(1) + field(4) + vector(heads * 32) + vector(opening);
    let full = common + vector(marker + 32 + 1 + 32);
    // Include even inherited heads and the full ML-DSA-65 signature.
    let payment_upper = common + field(1) + vector(marker) + field(3309);
    (opening, full, payment_upper)
}

fn aligned_cap(heads: usize) -> usize {
    (0..=MAX_TERMINAL / 8)
        .rev()
        .map(|w| w * 8)
        .find(|&n| {
            let (_, full, payment) = sizes(heads, n);
            full <= 5120 && payment < 10034
        })
        .expect("prefix fits")
}

// Prefix lengths suffice for one serial history without forks. The sender
// appends Send. The receiver joins the two prefixes then appends Credit.
// Each operation reserves a final redemption, which never feeds a later Send.
fn history(
    allowances: [u128; WALLETS],
    transfers: &[(usize, usize, u128, u128)],
    exit: usize,
) -> [usize; WALLETS] {
    let mut balance = allowances;
    let mut heads = [[0usize; WALLETS]; WALLETS];
    for (i, &amount) in balance.iter().enumerate() {
        heads[i][i] = 1 + usize::from(amount > 0);
    }
    for &(a, b, amount, fee) in transfers {
        assert_ne!(a, b);
        assert!(amount > 0 && heads[a][a] + 1 < EVENTS && heads[b][b] + 1 < EVENTS);
        balance[a] = balance[a]
            .checked_sub(amount.checked_add(fee).unwrap())
            .unwrap();
        balance[b] = balance[b].checked_add(amount).unwrap();
        heads[a][a] += 1;
        let sent = heads[a];
        assert!(sent[b] <= heads[b][b]);
        for (n, m) in heads[b].iter_mut().zip(sent) {
            *n = (*n).max(m);
        }
        heads[b][b] += 1;
        for row in heads {
            for (i, n) in row.into_iter().enumerate() {
                assert!(n <= heads[i][i] && n < EVENTS);
            }
        }
    }
    assert!(balance[exit] > 0 && heads[exit][exit] < EVENTS);
    heads[exit][exit] += 1;
    heads[exit]
}

#[test]
fn changing_history_changes_the_limit() {
    let legs = [(0, 1, 10, 0), (1, 0, 4, 1), (0, 1, 3, 0), (1, 0, 1, 0)];
    for (n, expected, limit) in [(3, 10, 2712), (4, 12, 2664)] {
        let row = history([100, 0, 0, 0], &legs[..n], legs[n - 1].1);
        let heads = row.iter().sum();
        assert_eq!(heads, expected);
        assert_eq!(aligned_cap(heads), limit);
        println!(
            "transfers={n} heads={heads} cap={limit} sizes={:?}",
            sizes(heads, limit)
        );
    }
    assert_eq!(sizes(10, 2712).1, 5099);
    assert_eq!(sizes(12, 2712).1, 5163);
    assert_eq!(sizes(8, 2712).2, 8283);
}

#[test]
fn four_loaded_wallets_attain_the_serial_bound() {
    let transfers = [
        (0, 1),
        (0, 1),
        (1, 2),
        (2, 0),
        (2, 0),
        (3, 1),
        (3, 2),
        (0, 3),
        (1, 3),
        (2, 3),
    ]
    .map(|(a, b)| (a, b, 1, 0));
    let row = history([25; WALLETS], &transfers, 3);
    assert_eq!(row, [7, 7, 7, 8]);
    let heads = row.iter().sum::<usize>();
    assert_eq!(heads, WALLETS * (EVENTS - 1) + 1);
    let cap = aligned_cap(heads);
    assert_eq!(cap, 2120);
    assert_eq!(sizes(heads, cap).1, 5115);
    assert_eq!(sizes(heads, cap + 8).1, 5123);
    assert_eq!(sizes(heads, 2712).1, 5707);
    assert_eq!(sizes(heads, 2125).1, 5120);
    assert_eq!(sizes(heads, 2126).1, 5121);
    for n in 1..=heads {
        let (_, full, paid) = sizes(n, cap);
        assert!(full <= 5120 && paid < 10034);
    }
    println!(
        "transfers=10 heads={heads} cap={cap} sizes={:?}",
        sizes(heads, cap)
    );
}
