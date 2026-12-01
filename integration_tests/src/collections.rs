//! Typed projections of canonical Torii collection rows used by integration fixtures.
use eyre::{Result, eyre};
use iroha::{
    blocking::Client,
    collections::{Collection, ListQuery},
    data_model::prelude::{AccountId, Permission},
};
use norito::json::{JsonDeserialize, Value};

/// Decode one required collection field, refusing missing or mismatched values.
///
/// # Errors
/// Returns an error for a row without `name` or with a value of another type.
pub fn field<T: JsonDeserialize>(row: &Value, name: &str) -> Result<T> {
    let value = row
        .get(name)
        .ok_or_else(|| eyre!("collection row is missing {name}"))?;
    Ok(norito::json::from_value(value.clone())?)
}

/// Read direct and role-derived permissions from the canonical account collection.
///
/// # Errors
/// Returns transport, response-validation or permission decoding failures.
pub fn permissions(client: &Client, account: &AccountId) -> Result<Vec<Permission>> {
    client
        .list(
            Collection::AccountPermissions(account.clone()),
            ListQuery::new(),
        )
        .map(|row| Ok(norito::json::from_value(row?)?))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::field;
    use iroha::data_model::prelude::Quantity;

    #[test]
    fn required_collection_field_preserves_type_and_refuses_missing_or_wrong_type() {
        let row = norito::json!({"quantity": "13"});
        assert_eq!(
            field::<Quantity>(&row, "quantity").unwrap(),
            Quantity::from(13_u32)
        );
        assert!(field::<Quantity>(&row, "absent").is_err());
        assert!(field::<Quantity>(&norito::json!({"quantity": []}), "quantity").is_err());
    }
}
