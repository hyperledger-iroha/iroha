//! Shared JSON item fixture for grouped fast/automatic parser tests.

use norito::json::JsonDeserialize;

#[derive(Debug, PartialEq, norito::derive::FastJson, norito::derive::FastJsonWrite)]
pub(super) struct Item {
    pub(super) id: u64,
    pub(super) name: String,
    pub(super) flag: bool,
}

impl JsonDeserialize for Item {
    fn json_deserialize(p: &mut norito::json::Parser<'_>) -> Result<Self, norito::json::Error> {
        p.skip_ws();
        p.consume_char(b'{')?;
        let mut id = None;
        let mut name = None;
        let mut flag = None;
        loop {
            p.skip_ws();
            if p.try_consume_char(b'}')? {
                break;
            }
            let key = p.parse_key()?;
            match key.as_ref() {
                "id" => id = Some(p.parse_u64()?),
                "name" => name = Some(p.parse_string()?),
                "flag" => flag = Some(p.parse_bool()?),
                _ => return Err(norito::json::Error::Message("unexpected key".into())),
            }
            let _ = p.consume_comma_if_present()?;
        }
        Ok(Item {
            id: id.unwrap(),
            name: name.unwrap(),
            flag: flag.unwrap(),
        })
    }
}
