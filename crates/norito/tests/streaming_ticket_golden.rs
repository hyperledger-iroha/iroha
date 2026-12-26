//! Golden fixtures for Norito streaming ticket payloads.
use norito::streaming::{StreamingTicket, TicketCapabilities, TicketPolicy, TicketRevocation};
fn sample_ticket() -> StreamingTicket {
    let capabilities = TicketCapabilities::from_bits(
        TicketCapabilities::LIVE | TicketCapabilities::HDR | TicketCapabilities::SPATIAL_AUDIO,
    );
    let policy = TicketPolicy {
        max_relays: 4,
        allowed_regions: vec!["us".into(), "jp".into()],
        max_bandwidth_kbps: Some(15_000),
    };
    StreamingTicket {
        ticket_id: [0x44; 32],
        owner: "soraQﾌﾛﾇ5ﾊ1r8LﾋNyZﾎtヰEﾈﾀﾜヰﾍﾚﾜｹｸ3kDNBﾏﾊ3wﾘﾘpﾄﾈﾆBAﾜEbtﾔﾐDTﾗpnｳ3ｴDSWJ6B3".to_owned(),
        dsid: 7,
        lane_id: 5,
        settlement_bucket: 2_048,
        start_slot: 21_000,
        expire_slot: 24_000,
        prepaid_teu: 120_000,
        chunk_teu: 64,
        fanout_quota: 12,
        key_commitment: [0x55; 32],
        nonce: 42,
        contract_sig: [0x66; 64],
        commitment: [0x77; 32],
        nullifier: [0x88; 32],
        proof_id: [0x99; 32],
        issued_at: 1_701_234_567,
        expires_at: 1_701_834_567,
        policy: Some(policy),
        capabilities,
    }
}
fn sample_revocation() -> TicketRevocation {
    TicketRevocation {
        ticket_id: [0xAA; 32],
        nullifier: [0xBB; 32],
        reason_code: 17,
        revocation_signature: [0xCC; 64],
    }
}
const STREAMING_TICKET_HEX: &str = "4e52543000003ceb13be2259a1e6a9ede8a0db8feb1c00c70200000000000042581230b94dcfd5020000000000000000400144014401440144014401440144014401440144014401440144014401440144014401440144014401440144014401440144014401440144014401440144014480017f736f726151efbe8cefbe9befbe8735efbe8a3172384cefbe8b4e795aefbe8e74e383b045efbe88efbe80efbe9ce383b0efbe8defbe9aefbe9cefbdb9efbdb8336b444e42efbe8fefbe8a3377efbe98efbe9870efbe84efbe88efbe864241efbe9c456274efbe94efbe904454efbe97706eefbdb333efbdb44453574a364233080700000000000000010508000800000000000008085200000000000008c05d00000000000010c0d401000000000000000000000000000440000000020c004001550155015501550155015501550155015501550155015501550155015501550155015501550155015501550155015501550155015501550155015501550155082a00000000000000800101660166016601660166016601660166016601660166016601660166016601660166016601660166016601660166016601660166016601660166016601660166016601660166016601660166016601660166016601660166016601660166016601660166016601660166016601660166016601660166016601660166016601664001770177017701770177017701770177017701770177017701770177017701770177017701770177017701770177017701770177017701770177017701770177400188018801880188018801880188018801880188018801880188018801880188018801880188018801880188018801880188018801880188018801880188018840019901990199019901990199019901990199019901990199019901990199019901990199019901990199019901990199019901990199019901990199019901990887c76665000000000847ef6f65000000001d011b0204001002000000000000000302757303026a70060104983a0000050419000000";
const TICKET_REVOCATION_HEX: &str = "4e5254300000c24c0578425118f84dabe7eac78922f6000701000000000000f16065a33ac61199024001aa01aa01aa01aa01aa01aa01aa01aa01aa01aa01aa01aa01aa01aa01aa01aa01aa01aa01aa01aa01aa01aa01aa01aa01aa01aa01aa01aa01aa01aa01aa01aa4001bb01bb01bb01bb01bb01bb01bb01bb01bb01bb01bb01bb01bb01bb01bb01bb01bb01bb01bb01bb01bb01bb01bb01bb01bb01bb01bb01bb01bb01bb01bb01bb021100800101cc01cc01cc01cc01cc01cc01cc01cc01cc01cc01cc01cc01cc01cc01cc01cc01cc01cc01cc01cc01cc01cc01cc01cc01cc01cc01cc01cc01cc01cc01cc01cc01cc01cc01cc01cc01cc01cc01cc01cc01cc01cc01cc01cc01cc01cc01cc01cc01cc01cc01cc01cc01cc01cc01cc01cc01cc01cc01cc01cc01cc01cc01cc01cc";
#[test]
fn streaming_ticket_golden() {
    let actual = norito::to_bytes(&sample_ticket()).expect("serialize streaming ticket");
    let expected = from_hex(STREAMING_TICKET_HEX);
    assert_eq!(
        actual,
        expected,
        "streaming ticket hex mismatch:\n{}",
        to_hex(&actual)
    );
}
#[test]
fn ticket_revocation_golden() {
    let actual = norito::to_bytes(&sample_revocation()).expect("serialize ticket revocation");
    let expected = from_hex(TICKET_REVOCATION_HEX);
    assert_eq!(
        actual,
        expected,
        "ticket revocation hex mismatch:\n{}",
        to_hex(&actual)
    );
}
fn from_hex(hex: &str) -> Vec<u8> {
    let clean: Vec<u8> = hex.bytes().filter(|b| !b.is_ascii_whitespace()).collect();
    clean
        .as_chunks::<2>()
        .0
        .iter()
        .map(|chunk| (decode_nibble(chunk[0]) << 4) | decode_nibble(chunk[1]))
        .collect()
}
fn decode_nibble(byte: u8) -> u8 {
    match byte {
        b'0'..=b'9' => byte - b'0',
        b'a'..=b'f' => 10 + byte - b'a',
        b'A'..=b'F' => 10 + byte - b'A',
        _ => panic!("invalid hex digit"),
    }
}
fn to_hex(bytes: &[u8]) -> String {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let mut out = String::with_capacity(bytes.len() * 2);
    for &byte in bytes {
        out.push(HEX[(byte >> 4) as usize] as char);
        out.push(HEX[(byte & 0x0f) as usize] as char);
    }
    out
}
