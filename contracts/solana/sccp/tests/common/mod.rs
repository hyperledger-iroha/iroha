//! Reading the shared vectors and encoding instructions from them.

#![allow(dead_code, reason = "each test program uses its own part")]

use std::{collections::BTreeMap, path::Path};

use sccp_taira_xor_solana::{
    hash::hints,
    processor::tag,
    wire::{commit_message, QC_LEN},
};

/// A JSON value of the vectors. Numbers keep their text.
#[derive(Clone, Debug)]
pub enum Json {
    Null,
    Bool(bool),
    Number(String),
    Text(String),
    List(Vec<Json>),
    Object(BTreeMap<String, Json>),
}

struct Parser<'a> {
    text: &'a [u8],
    at: usize,
}

impl Parser<'_> {
    fn skip(&mut self) -> u8 {
        while self.text[self.at].is_ascii_whitespace() {
            self.at += 1;
        }
        self.text[self.at]
    }

    fn expect(&mut self, word: &str) {
        assert!(
            self.text[self.at..].starts_with(word.as_bytes()),
            "expected {word} at {}",
            self.at
        );
        self.at += word.len();
    }

    fn string(&mut self) -> String {
        self.expect("\"");
        let mut out = Vec::new();
        loop {
            match self.text[self.at] {
                b'"' => break,
                b'\\' => {
                    self.at += 1;
                    if self.text[self.at] == b'u' {
                        let digits = &self.text[self.at + 1..self.at + 5];
                        let digits = std::str::from_utf8(digits).expect("four digits");
                        let code = u32::from_str_radix(digits, 16).expect("four digits");
                        // The vectors have no character beyond the basic plane.
                        let character = char::from_u32(code).expect("a whole character");
                        out.extend(character.encode_utf8(&mut [0; 4]).as_bytes());
                        self.at += 5;
                        continue;
                    }
                    assert!(
                        matches!(self.text[self.at], b'"' | b'\\' | b'/'),
                        "escape not used by the vectors"
                    );
                }
                _ => {}
            }
            out.push(self.text[self.at]);
            self.at += 1;
        }
        self.at += 1;
        String::from_utf8(out).expect("UTF-8")
    }

    /// Runs `item` for each element up to `close`.
    fn items(&mut self, close: u8, mut item: impl FnMut(&mut Self)) {
        self.at += 1;
        while self.skip() != close {
            item(self);
            if self.skip() == b',' {
                self.at += 1;
            }
        }
        self.at += 1;
    }

    fn value(&mut self) -> Json {
        match self.skip() {
            b'{' => {
                let mut out = BTreeMap::new();
                self.items(b'}', |parser| {
                    let key = parser.string();
                    parser.skip();
                    parser.expect(":");
                    assert!(out.insert(key, parser.value()).is_none(), "duplicate key");
                });
                Json::Object(out)
            }
            b'[' => {
                let mut out = Vec::new();
                self.items(b']', |parser| out.push(parser.value()));
                Json::List(out)
            }
            b'"' => Json::Text(self.string()),
            b't' => {
                self.expect("true");
                Json::Bool(true)
            }
            b'f' => {
                self.expect("false");
                Json::Bool(false)
            }
            b'n' => {
                self.expect("null");
                Json::Null
            }
            _ => {
                let start = self.at;
                while matches!(self.text[self.at], b'0'..=b'9' | b'-') {
                    self.at += 1;
                }
                Json::Number(String::from_utf8(self.text[start..self.at].to_vec()).expect("digits"))
            }
        }
    }
}

impl Json {
    pub fn read(name: &str) -> Self {
        let path = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../../fixtures/sccp")
            .join(name);
        let text =
            std::fs::read(&path).unwrap_or_else(|error| panic!("{}: {error}", path.display()));
        Parser { text: &text, at: 0 }.value()
    }

    pub fn find(&self, key: &str) -> Option<&Self> {
        let Self::Object(fields) = self else {
            panic!("no object around {key}")
        };
        fields.get(key)
    }

    pub fn get(&self, key: &str) -> &Self {
        self.find(key).unwrap_or_else(|| panic!("no field {key}"))
    }

    pub fn text(&self) -> &str {
        match self {
            Self::Text(text) | Self::Number(text) => text,
            other => panic!("no text: {other:?}"),
        }
    }

    pub fn number(&self) -> u64 {
        self.text()
            .parse()
            .unwrap_or_else(|_| panic!("no u64: {self:?}"))
    }

    pub fn flag(&self) -> bool {
        match self {
            Self::Bool(flag) => *flag,
            Self::Number(number) => number != "0",
            other => panic!("no flag: {other:?}"),
        }
    }

    pub fn list(&self) -> &[Self] {
        let Self::List(items) = self else {
            panic!("no list: {self:?}")
        };
        items
    }

    pub fn object(&self) -> &BTreeMap<String, Self> {
        let Self::Object(fields) = self else {
            panic!("no object: {self:?}")
        };
        fields
    }

    pub fn is_null(&self) -> bool {
        matches!(self, Self::Null)
    }

    pub fn bytes(&self) -> Vec<u8> {
        let digits = self.text().strip_prefix("0x").expect("hexadecimal text");
        (0..digits.len())
            .step_by(2)
            .map(|at| u8::from_str_radix(&digits[at..at + 2], 16).expect("hex"))
            .collect()
    }

    pub fn array<const N: usize>(&self) -> [u8; N] {
        self.bytes()
            .try_into()
            .unwrap_or_else(|bytes: Vec<u8>| panic!("{} bytes, not {N}", bytes.len()))
    }
}

/// The 132 deployment parameters of a scenario.
pub fn params(deployment: &Json) -> [u8; 132] {
    let pin = deployment.get("pin");
    let mut out = deployment.get("taira_network_id").bytes();
    out.extend(deployment.get("consensus_instance").bytes());
    out.extend(
        u32::try_from(deployment.get("route_revision").number())
            .expect("u32")
            .to_be_bytes(),
    );
    out.extend(deployment.get("max_wrapped_supply").number().to_be_bytes());
    out.extend(pin.get("generation").number().to_be_bytes());
    out.extend(pin.get("committee_root").bytes());
    out.extend(pin.get("start_height").number().to_be_bytes());
    out.extend(pin.get("until_ms").number().to_be_bytes());
    out.try_into().expect("132 bytes")
}

/// Concatenated keys of a list of hexadecimal keys.
pub fn keys(list: &Json) -> Vec<u8> {
    list.list().iter().flat_map(Json::bytes).collect()
}

/// The body of a certificate instruction without successor keys.
pub fn certificate(instance: &[u8; 32], fields: &Json, signature: &Json) -> Vec<u8> {
    let qc: [u8; QC_LEN] = fields.get("qc").array();
    let header = fields.get("header").array();
    let message = commit_message(instance, &qc, &header);
    let mut out = qc.to_vec();
    out.extend(header);
    out.extend(signature.array::<96>());
    out.extend(hints::for_message(&message).expect("hints"));
    out
}

fn path(out: &mut Vec<u8>, path: &Json) {
    out.push(u8::try_from(path.list().len()).expect("short path"));
    path.list()
        .iter()
        .for_each(|sibling| out.extend(sibling.array::<32>()));
}

/// The encoded leaf proof of a message or control proof.
pub fn leaf_proof(proof: &Json) -> Vec<u8> {
    let block = proof.get("block");
    let small = |value: &Json| u32::try_from(value.number()).expect("u32").to_be_bytes();
    let mut out = small(proof.get("leafIndex")).to_vec();
    path(&mut out, proof.get("path"));
    out.extend(block.get("height").number().to_be_bytes());
    out.extend(block.get("sccpRoot").array::<32>());
    out.extend(small(block.get("messageCount")));
    out.extend(block.get("historyIndex").number().to_be_bytes());
    path(&mut out, block.get("historyPath"));
    out
}

/// The control fields of a control proof.
pub fn control(proof: &Json) -> Vec<u8> {
    let mut out = proof.get("controlNonce").number().to_be_bytes().to_vec();
    out.push(u8::try_from(proof.get("track").number()).expect("u8"));
    out.push(u8::from(proof.get("parliamentPaused").flag()));
    out.extend(proof.get("fastPauseUntilMs").number().to_be_bytes());
    out.extend(proof.get("certificateId").array::<32>());
    out.extend(proof.get("effectHash").array::<32>());
    out
}

/// The instruction data of a scenario step.
pub fn instruction(vectors: &Json, instance: &[u8; 32], step: &Json) -> Vec<u8> {
    let header = || step.get("checkpoint").get("header").bytes();
    match step.get("call").text() {
        "submit" => {
            let entry = vectors
                .get("certificates")
                .get(step.get("certificates").list()[0].text());
            let mut out = vec![tag::SUBMIT];
            out.extend(certificate(instance, entry, entry.get("signature")));
            let following = &step.get("next_keys").list()[0];
            if !following.is_null() {
                out.extend(keys(
                    vectors.get("committees").get(following.text()).get("keys"),
                ));
            }
            out
        }
        call @ ("finalize" | "void_expired") => {
            let mut out = vec![if call == "finalize" {
                tag::FINALIZE
            } else {
                tag::VOID_EXPIRED
            }];
            out.extend(header());
            out.extend(leaf_proof(step.get("proof")));
            out.extend(step.get("proof").get("payload").bytes());
            out
        }
        "apply_control" => {
            let mut out = vec![tag::APPLY_CONTROL];
            out.extend(header());
            out.extend(control(step.get("proof")));
            out.extend(leaf_proof(step.get("proof")));
            out
        }
        "void_frozen" => {
            let mut out = vec![tag::VOID_FROZEN];
            out.extend(step.get("nonce").number().to_be_bytes());
            out
        }
        other => panic!("unknown call {other}"),
    }
}
