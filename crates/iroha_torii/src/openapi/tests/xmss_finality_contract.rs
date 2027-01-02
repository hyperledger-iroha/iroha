//! The public archive serves an exact interval as opaque bytes.

use super::*;
use iroha_core::sumeragi::finality::xmss;

#[test]
fn xmss_archive_documents_exact_selectors_and_binary_response() {
    let route = route_catalog::sumeragi::XMSS_PROOF;
    let document = generate_spec();
    let operation = openapi_operation(&document, route.path(), "get");
    assert_eq!(
        operation.get(ROUTE_AUTH_EXTENSION),
        Some(&route_auth_metadata(route))
    );
    assert_eq!(
        operation.get("security"),
        standard_security_requirements(route.authentication()).as_ref()
    );
    scalar_contracts! { operation.get(TOOL_EFFECT_EXTENSION) => Text("read"); }
    assert_eq!(operation_parameters(operation).len(), 2);
    for selector in ["first", "last"] {
        let parameter = operation_parameter(operation, selector);
        let schema = parameter_schema(parameter);
        scalar_contracts! {
            parameter.get("in") => Text("path");
            parameter.get("required") => Flag(true);
            schema.get("type") => Text("integer");
            schema.get("format") => Text("uint64");
            schema.get("minimum") => Unsigned(2);
            schema.get("maximum") => Unsigned(1_u64 << 31);
        }
    }
    let content = response_content(operation, "200");
    assert_eq!(
        content.keys().map(String::as_str).collect::<BTreeSet<_>>(),
        contract_word_set("application/octet-stream")
    );
    let binary = &content["application/octet-stream"]["schema"];
    let responses = operation_responses(operation);
    let cache = &responses["200"]["headers"]["Cache-Control"];
    let missing = &responses["404"]["headers"]["X-Iroha-Reject-Code"];
    scalar_contracts! {
        binary.get("type") => Text("string");
        binary.get("format") => Text("binary");
        binary.get("minLength") => Unsigned(1);
        binary.get("maxLength") => Unsigned(u64::try_from(xmss::MAX_PROOF_BYTES).unwrap());
        cache.get("required") => Flag(true);
        cache["schema"].get("const") => Text("no-store");
        missing.get("required") => Flag(true);
        missing["schema"].get("const") => Text("xmss_proof_unavailable");
    }
    for status in ["400", "403", "404", "429", "500", "503"] {
        assert_eq!(
            operation_response_schema_ref(operation, status, route.path()),
            "#/components/schemas/ErrorEnvelope"
        );
    }
}
