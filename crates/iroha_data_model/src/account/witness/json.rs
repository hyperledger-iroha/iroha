//! JSON form of authority witnesses (`specs/account_id_commitment.md` section
//! 11 item 10): the JSON form of [`AccountController`](super::AccountController),
//! read without decoding any key.
//!
//! A single-key witness is `{"kind":"Single","payload":"<key>"}` and a multisig
//! witness `{"kind":"Multisig","payload":{"version":1,"threshold":2,"members":
//! [{"public_key":"<key>","weight":1},...]}}`, where `<key>` is the canonical
//! multihash text of a `PublicKey`. The decoder reads each key's algorithm and
//! bytes from that text (`iroha_crypto::public_key_text_parts`) and checks
//! nothing else: like the Norito decoder it leaves the structure to step W3.

use iroha_crypto::{Algorithm, PublicKeyText, public_key_text_parts};
use norito::json::{self, BoundedJsonError, JsonDeserialize, JsonSerialize, JsonWriteSink, Parser};

use super::{AuthorityWitness, AuthorityWitnessMember, AuthorityWitnessPolicy};

/// A witness key written in the `PublicKey` spelling.
struct KeyText<'a> {
    algorithm: Algorithm,
    key: &'a [u8],
}

impl KeyText<'_> {
    fn text(&self) -> String {
        PublicKeyText::new(self.algorithm, self.key).to_string()
    }
}

impl JsonSerialize for KeyText<'_> {
    fn json_serialize(&self, out: &mut String) {
        JsonSerialize::json_serialize(self.text().as_str(), out);
    }

    fn json_serialize_to(&self, out: &mut dyn JsonWriteSink) -> Result<(), BoundedJsonError> {
        json::write_json_string_to(&self.text(), out)
    }
}

/// A witness key read from the `PublicKey` spelling without decoding it.
struct OwnedKeyText {
    algorithm: Algorithm,
    key: Vec<u8>,
}

impl OwnedKeyText {
    fn parse(text: &str) -> Result<Self, json::Error> {
        public_key_text_parts(text)
            .map(|(algorithm, key)| Self { algorithm, key })
            .map_err(|_| json::Error::Message("invalid public key".to_owned()))
    }
}

impl JsonDeserialize for OwnedKeyText {
    fn json_deserialize(parser: &mut Parser<'_>) -> Result<Self, json::Error> {
        let text: String = JsonDeserialize::json_deserialize(parser)?;
        Self::parse(&text)
    }

    fn json_from_value(value: &json::Value) -> Result<Self, json::Error> {
        let json::Value::String(text) = value else {
            return Err(json::Error::Message("invalid public key".to_owned()));
        };
        Self::parse(text)
    }
}

// Writers: borrowed views with the derived envelope of `AccountController`,
// `MultisigPolicy` and `MultisigMember`.

#[derive(crate::DeriveJsonSerialize)]
#[norito(tag = "kind", content = "payload")]
enum WitnessJsonRef<'a> {
    Single(KeyText<'a>),
    Multisig(PolicyJsonRef<'a>),
}

#[derive(crate::DeriveJsonSerialize)]
struct PolicyJsonRef<'a> {
    version: u8,
    threshold: u16,
    members: Vec<MemberJsonRef<'a>>,
}

#[derive(crate::DeriveJsonSerialize)]
struct MemberJsonRef<'a> {
    public_key: KeyText<'a>,
    weight: u16,
}

impl<'a> From<&'a AuthorityWitness> for WitnessJsonRef<'a> {
    fn from(witness: &'a AuthorityWitness) -> Self {
        match witness {
            AuthorityWitness::Single { algorithm, key } => Self::Single(KeyText {
                algorithm: *algorithm,
                key,
            }),
            AuthorityWitness::Multisig(policy) => Self::Multisig(policy.into()),
        }
    }
}

impl<'a> From<&'a AuthorityWitnessPolicy> for PolicyJsonRef<'a> {
    fn from(policy: &'a AuthorityWitnessPolicy) -> Self {
        Self {
            version: policy.version,
            threshold: policy.threshold,
            members: policy.members.iter().map(MemberJsonRef::from).collect(),
        }
    }
}

impl<'a> From<&'a AuthorityWitnessMember> for MemberJsonRef<'a> {
    fn from(member: &'a AuthorityWitnessMember) -> Self {
        Self {
            public_key: KeyText {
                algorithm: member.algorithm,
                key: &member.key,
            },
            weight: member.weight,
        }
    }
}

// Readers: the same envelope with the strictness of the `AccountController`,
// `MultisigPolicy` and `MultisigMember` decoders (`controller.rs`,
// `controller/canonical_decode.rs`), minus key decoding and policy validation.

#[derive(crate::DeriveJsonDeserialize)]
#[norito(
    tag = "kind",
    content = "payload",
    deny_unknown_fields,
    no_fast_from_json
)]
enum WitnessJson {
    Single(OwnedKeyText),
    Multisig(AuthorityWitnessPolicy),
}

#[derive(crate::DeriveJsonDeserialize)]
#[norito(deny_unknown_fields, no_fast_from_json)]
struct PolicyJson {
    version: u8,
    threshold: u16,
    members: Vec<AuthorityWitnessMember>,
}

#[derive(crate::DeriveJsonDeserialize)]
#[norito(deny_unknown_fields, no_fast_from_json)]
struct MemberJson {
    public_key: OwnedKeyText,
    weight: u16,
}

impl From<WitnessJson> for AuthorityWitness {
    fn from(witness: WitnessJson) -> Self {
        match witness {
            WitnessJson::Single(OwnedKeyText { algorithm, key }) => Self::Single { algorithm, key },
            WitnessJson::Multisig(policy) => Self::Multisig(policy),
        }
    }
}

impl From<PolicyJson> for AuthorityWitnessPolicy {
    fn from(policy: PolicyJson) -> Self {
        Self::new(policy.version, policy.threshold, policy.members)
    }
}

impl From<MemberJson> for AuthorityWitnessMember {
    fn from(member: MemberJson) -> Self {
        Self::new(
            member.public_key.algorithm,
            member.public_key.key,
            member.weight,
        )
    }
}

macro_rules! witness_json {
    ($target:ty, $writer:ty, $reader:ty) => {
        impl JsonSerialize for $target {
            fn json_serialize(&self, out: &mut String) {
                JsonSerialize::json_serialize(&<$writer>::from(self), out);
            }

            fn json_serialize_to(
                &self,
                out: &mut dyn JsonWriteSink,
            ) -> Result<(), BoundedJsonError> {
                JsonSerialize::json_serialize_to(&<$writer>::from(self), out)
            }
        }

        impl JsonDeserialize for $target {
            fn json_deserialize(parser: &mut Parser<'_>) -> Result<Self, json::Error> {
                <$reader as JsonDeserialize>::json_deserialize(parser).map(Self::from)
            }
        }
    };
}

witness_json!(AuthorityWitness, WitnessJsonRef<'_>, WitnessJson);
witness_json!(AuthorityWitnessPolicy, PolicyJsonRef<'_>, PolicyJson);
witness_json!(AuthorityWitnessMember, MemberJsonRef<'_>, MemberJson);
