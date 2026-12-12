//! Quick helper to compile an inline Kotodama source string and dump SCALLs.
use iroha_data_model::account::AccountId;
use ivm::{Memory, ProgramMetadata, decode as ivm_decode};
use kotodama_lang::compiler::Compiler as KotodamaCompiler;
fn dump(src: &str) {
    let code = KotodamaCompiler::new()
        .compile_source(src)
        .expect("compile");
    let parsed = ProgramMetadata::parse(&code).expect("parse meta");
    let bytes = &code[parsed.code_offset..];
    let mut mem = Memory::new();
    mem.load_code(bytes)
        .expect("example program fits code region");
    println!("code_len={}, off={}", code.len(), parsed.code_offset);
    let mut count = 0;
    let mut pc = 0u64;
    while pc + 4 <= mem.code_len() {
        let w = ivm_decode(&mem, pc).unwrap();
        let opcode = ivm::instruction::wide::opcode(w);
        if opcode == ivm::instruction::wide::system::SCALL {
            let number = ivm::encoding::wide::decode_scall(w);
            println!("SCALL @+{pc} number=0x{number:06x}");
        }
        if count < 32 {
            println!("+{pc:03}: op=0x{opcode:02x} raw=0x{w:08x}");
            count += 1;
        }
        pc += 4;
    }
}
fn main() {
    // Case 1: create_nfts_for_all_users + set_account_detail
    let src1 = "seiyaku Sample1 { permission Admin;  kotoage fn run() authorize(Admin) { ledger::nft::create_for_all_users(); ledger::account::set_metadata(account: context::authority(), key: Name::parse(\"cursor\"), value: Json::parse(\"{\\\"cursor\\\":1,\\\"query\\\":\\\"sc_dummy\\\"}\")); } }";
    println!("-- case 1 --");
    dump(src1);
    // Case 2: typed NFT syscalls
    println!("-- case 2 --");
    dump(&typed_nft_source());
}

/// Published sample keys `ALICE` and `BOB` (`iroha_test_samples`).
const ALICE_PUBLIC_KEY: &str =
    "ed0120CE7FA46C9DCE7EA4B125E2E36BDB63EA33073E7590AC92816AE1E861B7048B03";
const BOB_PUBLIC_KEY: &str =
    "ed012004FF5B81046DDCCF19E2E451C45DFB6F53759D4EB30FA2EFA807284D1CC33016";

/// The SORA-network I105 literal of the single-key account of `public_key`,
/// built from the key so that it takes the account ID layout of the build.
fn account_literal(public_key: &str) -> String {
    let key = public_key
        .parse::<iroha_crypto::PublicKey>()
        .expect("sample public key");
    AccountId::new(key)
        .to_i105_for_discriminant(0x02F1)
        .expect("SORA I105 literal")
}

/// Case 2: mint an NFT to Alice and transfer it to Bob.
fn typed_nft_source() -> String {
    let alice = account_literal(ALICE_PUBLIC_KEY);
    let bob = account_literal(BOB_PUBLIC_KEY);
    format!(
        "seiyaku Sample2 {{ permission Admin;  kotoage fn run() authorize(Admin) {{ ledger::nft::mint(NftId::parse(\"n0$wonderland\"), AccountId::parse(\"{alice}\")); ledger::nft::transfer(source: AccountId::parse(\"{alice}\"), nft: NftId::parse(\"n0$wonderland\"), destination: AccountId::parse(\"{bob}\")); }} }}"
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The source is the one this example compiled before its accounts were
    /// built from their keys.
    ///
    /// TODO(account-id cutover): the literals are in the retired layout; the
    /// pin regenerates with the fixtures of section 9.1.
    #[test]
    fn typed_nft_source_keeps_its_retired_literals() {
        assert_eq!(
            typed_nft_source(),
            "seiyaku Sample2 { permission Admin;  kotoage fn run() authorize(Admin) { ledger::nft::mint(NftId::parse(\"n0$wonderland\"), AccountId::parse(\"soraQｺUS3ｷaaｶヰﾛRkﾃgyYﾚMQｱFQ3ｶﾚﾁbPKﾔﾁﾕuﾕ98FJFｾzｽﾍﾙr4jWNKヰHｦfAﾒvgDDU8SJ\")); ledger::nft::transfer(source: AccountId::parse(\"soraQｺUS3ｷaaｶヰﾛRkﾃgyYﾚMQｱFQ3ｶﾚﾁbPKﾔﾁﾕuﾕ98FJFｾzｽﾍﾙr4jWNKヰHｦfAﾒvgDDU8SJ\"), nft: NftId::parse(\"n0$wonderland\"), destination: AccountId::parse(\"soraQﾌaHｲﾇｷﾀZQMｻDA6aﾔｸ7ｹｾBCBwL87ﾂﾋyﾙ8vDﾚAmrbXP4QﾙｻSｹｦﾗxﾅS56rVb7KCP25P\")); } }"
        );
    }
}
