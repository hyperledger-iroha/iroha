    use iroha_crypto::fhe_bfv as schema_bfv;
    use norito::json::Value as CatalogValue;

    const INVALID_CATALOG: &str = "invalid proof-schema expectation catalog";
    const PROOF_SCHEMA_EXPECTATIONS: &[u8] =
        include_bytes!("fixtures/proof_schema_expectations.v1.json");
    const PROOF_SCHEMA_EXPECTATIONS_BLAKE3: [u8; 32] = [
        0x18, 0xe5, 0xaf, 0x2d, 0xb9, 0x4f, 0xd9, 0xba, 0x5e, 0x4a, 0xe1, 0xbc, 0xa2, 0x7c, 0x28,
        0xc4, 0x1d, 0x0b, 0xfa, 0x4c, 0x3a, 0x07, 0x47, 0xec, 0x11, 0x4a, 0xd5, 0xab, 0xd1, 0xaa,
        0x6c, 0xeb,
    ];
    const CASE_IDS: [&str; 6] = [
        "input_admission",
        "public_key_statement",
        "public_key_input",
        "bootstrap_key",
        "full_bootstrap_material",
        "full_bootstrap_execution",
    ];

    enum ProofSchemaCase {
        InputAdmission,
        PublicKeyStatement,
        PublicKeyInput,
        BootstrapKey,
        FullBootstrapMaterial,
        FullBootstrapExecution,
    }

    fn catalog_text(value: &CatalogValue) -> &str {
        value.as_str().expect(INVALID_CATALOG)
    }

    fn catalog_array(value: &CatalogValue) -> &[CatalogValue] {
        value.as_array().expect(INVALID_CATALOG)
    }

    fn catalog_u64(value: &CatalogValue) -> u64 {
        value.as_u64().expect(INVALID_CATALOG)
    }

    fn catalog_bool(value: &CatalogValue) -> bool {
        value.as_bool().expect(INVALID_CATALOG)
    }

    #[allow(clippy::too_many_lines)]
    fn proof_schema_symbol_bytes(symbol: &str) -> &'static [u8] {
        use schema_bfv::*;
        match symbol {
            "BFV_CIPHERTEXT_PROOF_STATEMENT_DOMAIN" => BFV_CIPHERTEXT_PROOF_STATEMENT_DOMAIN,
            "BFV_BOUNDED_NOISE_CIPHERTEXT_PROOF_STATEMENT_DOMAIN" => {
                BFV_BOUNDED_NOISE_CIPHERTEXT_PROOF_STATEMENT_DOMAIN
            }
            "BFV_EXACT_RESIDUAL_CIPHERTEXT_PROOF_INPUT_MATERIAL_DIGEST_DOMAIN" => {
                BFV_EXACT_RESIDUAL_CIPHERTEXT_PROOF_INPUT_MATERIAL_DIGEST_DOMAIN
            }
            "BFV_BOUNDED_NOISE_CIPHERTEXT_PROOF_INPUT_MATERIAL_DIGEST_DOMAIN" => {
                BFV_BOUNDED_NOISE_CIPHERTEXT_PROOF_INPUT_MATERIAL_DIGEST_DOMAIN
            }
            "BFV_PUBLIC_KEY_PROOF_STATEMENT_DOMAIN" => BFV_PUBLIC_KEY_PROOF_STATEMENT_DOMAIN,
            "BFV_BOUNDED_NOISE_PUBLIC_KEY_PROOF_STATEMENT_DOMAIN" => {
                BFV_BOUNDED_NOISE_PUBLIC_KEY_PROOF_STATEMENT_DOMAIN
            }
            "BFV_EXACT_RESIDUAL_PUBLIC_KEY_PROOF_INPUT_MATERIAL_DIGEST_DOMAIN" => {
                BFV_EXACT_RESIDUAL_PUBLIC_KEY_PROOF_INPUT_MATERIAL_DIGEST_DOMAIN
            }
            "BFV_BOUNDED_NOISE_PUBLIC_KEY_PROOF_INPUT_MATERIAL_DIGEST_DOMAIN" => {
                BFV_BOUNDED_NOISE_PUBLIC_KEY_PROOF_INPUT_MATERIAL_DIGEST_DOMAIN
            }
            "BFV_BOOTSTRAP_KEY_ROUND_REFRESH_SUMMARY_DIGEST_DOMAIN" => {
                BFV_BOOTSTRAP_KEY_ROUND_REFRESH_SUMMARY_DIGEST_DOMAIN
            }
            "BFV_BOOTSTRAP_KEY_ZERO_REFRESH_SUMMARY_DIGEST_DOMAIN" => {
                BFV_BOOTSTRAP_KEY_ZERO_REFRESH_SUMMARY_DIGEST_DOMAIN
            }
            "BFV_REFRESH_TRANSCRIPT_DIGEST_DOMAIN" => BFV_REFRESH_TRANSCRIPT_DIGEST_DOMAIN,
            "BFV_BOUNDED_NOISE_REFRESH_TRANSCRIPT_DIGEST_DOMAIN" => {
                BFV_BOUNDED_NOISE_REFRESH_TRANSCRIPT_DIGEST_DOMAIN
            }
            "BFV_ENCRYPT_SEED_DERIVATION_DOMAIN" => BFV_ENCRYPT_SEED_DERIVATION_DOMAIN,
            "BFV_BOUNDED_NOISE_ENCRYPT_SEED_DERIVATION_DOMAIN" => {
                BFV_BOUNDED_NOISE_ENCRYPT_SEED_DERIVATION_DOMAIN
            }
            "BFV_BOOTSTRAP_REFRESH_ROUND_SEED_DERIVATION_DOMAIN" => {
                BFV_BOOTSTRAP_REFRESH_ROUND_SEED_DERIVATION_DOMAIN
            }
            "BFV_BOUNDED_NOISE_BOOTSTRAP_REFRESH_ROUND_SEED_DERIVATION_DOMAIN" => {
                BFV_BOUNDED_NOISE_BOOTSTRAP_REFRESH_ROUND_SEED_DERIVATION_DOMAIN
            }
            "BFV_BOOTSTRAP_KEY_ZERO_REFRESH_PROOF_STATEMENT_DOMAIN" => {
                BFV_BOOTSTRAP_KEY_ZERO_REFRESH_PROOF_STATEMENT_DOMAIN
            }
            "BFV_BOUNDED_NOISE_BOOTSTRAP_KEY_ZERO_REFRESH_PROOF_STATEMENT_DOMAIN" => {
                BFV_BOUNDED_NOISE_BOOTSTRAP_KEY_ZERO_REFRESH_PROOF_STATEMENT_DOMAIN
            }
            "BFV_BOOTSTRAP_KEY_TRANSCRIPT_ZERO_REFRESH_PROOF_STATEMENT_DOMAIN" => {
                BFV_BOOTSTRAP_KEY_TRANSCRIPT_ZERO_REFRESH_PROOF_STATEMENT_DOMAIN
            }
            "BFV_BOUNDED_NOISE_BOOTSTRAP_KEY_TRANSCRIPT_ZERO_REFRESH_PROOF_STATEMENT_DOMAIN" => {
                BFV_BOUNDED_NOISE_BOOTSTRAP_KEY_TRANSCRIPT_ZERO_REFRESH_PROOF_STATEMENT_DOMAIN
            }
            "BFV_FULL_BOOTSTRAP_MATERIAL_PROOF_STATEMENT_DOMAIN" => {
                BFV_FULL_BOOTSTRAP_MATERIAL_PROOF_STATEMENT_DOMAIN
            }
            "BFV_FULL_BOOTSTRAP_MATERIAL_PROOF_INPUT_MATERIAL_DIGEST_DOMAIN" => {
                BFV_FULL_BOOTSTRAP_MATERIAL_PROOF_INPUT_MATERIAL_DIGEST_DOMAIN
            }
            "BFV_FULL_BOOTSTRAP_EXECUTION_PROOF_STATEMENT_DOMAIN" => {
                BFV_FULL_BOOTSTRAP_EXECUTION_PROOF_STATEMENT_DOMAIN
            }
            "BFV_FULL_BOOTSTRAP_EXECUTION_PROOF_INPUT_MATERIAL_DIGEST_DOMAIN" => {
                BFV_FULL_BOOTSTRAP_EXECUTION_PROOF_INPUT_MATERIAL_DIGEST_DOMAIN
            }
            "BFV_FULL_BOOTSTRAP_EXECUTION_PROVER_INPUT_MATERIAL_DIGEST_DOMAIN" => {
                BFV_FULL_BOOTSTRAP_EXECUTION_PROVER_INPUT_MATERIAL_DIGEST_DOMAIN
            }
            "BFV_FULL_BOOTSTRAP_ARITHMETIC_AIR_EVALUATION_MATERIAL_DIGEST_DOMAIN" => {
                BFV_FULL_BOOTSTRAP_ARITHMETIC_AIR_EVALUATION_MATERIAL_DIGEST_DOMAIN
            }
            "BFV_FULL_BOOTSTRAP_ARITHMETIC_TRACE_PUBLIC_OPENING_MATERIAL_DIGEST_DOMAIN" => {
                BFV_FULL_BOOTSTRAP_ARITHMETIC_TRACE_PUBLIC_OPENING_MATERIAL_DIGEST_DOMAIN
            }
            "BFV_FULL_BOOTSTRAP_ARITHMETIC_TRACE_MATERIAL_DIGEST_DOMAIN" => {
                BFV_FULL_BOOTSTRAP_ARITHMETIC_TRACE_MATERIAL_DIGEST_DOMAIN
            }
            "BFV_FULL_BOOTSTRAP_ARITHMETIC_AIR_CONSTRAINT_SYSTEM_DIGEST_DOMAIN" => {
                BFV_FULL_BOOTSTRAP_ARITHMETIC_AIR_CONSTRAINT_SYSTEM_DIGEST_DOMAIN
            }
            "BFV_FULL_BOOTSTRAP_PROOF_KEY_MATERIAL_COMMITMENT_DOMAIN" => {
                BFV_FULL_BOOTSTRAP_PROOF_KEY_MATERIAL_COMMITMENT_DOMAIN
            }
            "BFV_FULL_BOOTSTRAP_PROOF_KEY_PAIR_COMMITMENT_DOMAIN" => {
                BFV_FULL_BOOTSTRAP_PROOF_KEY_PAIR_COMMITMENT_DOMAIN
            }
            "BFV_FULL_BOOTSTRAP_CIRCUIT_MATERIAL_DIGEST_DOMAIN" => {
                BFV_FULL_BOOTSTRAP_CIRCUIT_MATERIAL_DIGEST_DOMAIN
            }
            "BFV_FULL_BOOTSTRAP_EVALUATOR_ARTIFACT_SET_DIGEST_DOMAIN" => {
                BFV_FULL_BOOTSTRAP_EVALUATOR_ARTIFACT_SET_DIGEST_DOMAIN
            }
            "BFV_FULL_BOOTSTRAP_CIRCUIT_ARTIFACT_BUNDLE_DIGEST_DOMAIN" => {
                BFV_FULL_BOOTSTRAP_CIRCUIT_ARTIFACT_BUNDLE_DIGEST_DOMAIN
            }
            _ => panic!("unknown proof-schema string symbol `{symbol}`"),
        }
    }

    fn proof_schema_symbol_u64(symbol: &str) -> u64 {
        use schema_bfv::*;
        match symbol {
            "BFV_CIPHERTEXT_PROOF_STATEMENT_MATERIAL_VERSION_V1" => {
                u64::from(BFV_CIPHERTEXT_PROOF_STATEMENT_MATERIAL_VERSION_V1)
            }
            "BFV_CIPHERTEXT_PROOF_STATEMENT_MATERIAL_FIELD_COUNT_V1" => {
                u64::from(BFV_CIPHERTEXT_PROOF_STATEMENT_MATERIAL_FIELD_COUNT_V1)
            }
            "BFV_EXACT_RESIDUAL_CIPHERTEXT_PROOF_INPUT_MATERIAL_VERSION_V1" => {
                u64::from(BFV_EXACT_RESIDUAL_CIPHERTEXT_PROOF_INPUT_MATERIAL_VERSION_V1)
            }
            "BFV_EXACT_RESIDUAL_CIPHERTEXT_PROOF_INPUT_MATERIAL_FIELD_COUNT_V1" => {
                u64::from(BFV_EXACT_RESIDUAL_CIPHERTEXT_PROOF_INPUT_MATERIAL_FIELD_COUNT_V1)
            }
            "BFV_BOUNDED_NOISE_CIPHERTEXT_PROOF_INPUT_MATERIAL_VERSION_V1" => {
                u64::from(BFV_BOUNDED_NOISE_CIPHERTEXT_PROOF_INPUT_MATERIAL_VERSION_V1)
            }
            "BFV_BOUNDED_NOISE_CIPHERTEXT_PROOF_INPUT_MATERIAL_FIELD_COUNT_V1" => {
                u64::from(BFV_BOUNDED_NOISE_CIPHERTEXT_PROOF_INPUT_MATERIAL_FIELD_COUNT_V1)
            }
            "BFV_PUBLIC_KEY_PROOF_STATEMENT_MATERIAL_VERSION_V1" => {
                u64::from(BFV_PUBLIC_KEY_PROOF_STATEMENT_MATERIAL_VERSION_V1)
            }
            "BFV_PUBLIC_KEY_PROOF_STATEMENT_MATERIAL_FIELD_COUNT_V1" => {
                u64::from(BFV_PUBLIC_KEY_PROOF_STATEMENT_MATERIAL_FIELD_COUNT_V1)
            }
            "BFV_EXACT_RESIDUAL_PUBLIC_KEY_PROOF_INPUT_MATERIAL_VERSION_V1" => {
                u64::from(BFV_EXACT_RESIDUAL_PUBLIC_KEY_PROOF_INPUT_MATERIAL_VERSION_V1)
            }
            "BFV_EXACT_RESIDUAL_PUBLIC_KEY_PROOF_INPUT_MATERIAL_FIELD_COUNT_V1" => {
                u64::from(BFV_EXACT_RESIDUAL_PUBLIC_KEY_PROOF_INPUT_MATERIAL_FIELD_COUNT_V1)
            }
            "BFV_BOUNDED_NOISE_PUBLIC_KEY_PROOF_INPUT_MATERIAL_VERSION_V1" => {
                u64::from(BFV_BOUNDED_NOISE_PUBLIC_KEY_PROOF_INPUT_MATERIAL_VERSION_V1)
            }
            "BFV_BOUNDED_NOISE_PUBLIC_KEY_PROOF_INPUT_MATERIAL_FIELD_COUNT_V1" => {
                u64::from(BFV_BOUNDED_NOISE_PUBLIC_KEY_PROOF_INPUT_MATERIAL_FIELD_COUNT_V1)
            }
            "BFV_BOOTSTRAP_KEY_TRANSCRIPT_PROOF_STATEMENT_MATERIAL_VERSION_V1" => {
                u64::from(BFV_BOOTSTRAP_KEY_TRANSCRIPT_PROOF_STATEMENT_MATERIAL_VERSION_V1)
            }
            "BFV_BOOTSTRAP_KEY_TRANSCRIPT_PROOF_STATEMENT_MATERIAL_FIELD_COUNT_V1" => {
                u64::from(BFV_BOOTSTRAP_KEY_TRANSCRIPT_PROOF_STATEMENT_MATERIAL_FIELD_COUNT_V1)
            }
            "BFV_REFRESH_TRANSCRIPT_DIGEST_MATERIAL_VERSION_V1" => {
                u64::from(BFV_REFRESH_TRANSCRIPT_DIGEST_MATERIAL_VERSION_V1)
            }
            "BFV_REFRESH_TRANSCRIPT_DIGEST_MATERIAL_FIELD_COUNT_V1" => {
                u64::from(BFV_REFRESH_TRANSCRIPT_DIGEST_MATERIAL_FIELD_COUNT_V1)
            }
            _ => panic!("unknown proof-schema numeric symbol `{symbol}`"),
        }
    }

    fn parse_proof_schema_catalog() -> CatalogValue {
        assert_eq!(
            blake3::hash(PROOF_SCHEMA_EXPECTATIONS).as_bytes(),
            &PROOF_SCHEMA_EXPECTATIONS_BLAKE3,
            "proof-schema expectation catalog bytes drifted"
        );
        let catalog = norito::json::from_slice_value(PROOF_SCHEMA_EXPECTATIONS)
            .expect("proof-schema expectation catalog must be valid Norito JSON");
        assert_eq!(catalog.as_object().expect(INVALID_CATALOG).len(), 5);
        assert_eq!(
            catalog_text(&catalog["format"]),
            "iroha.soracloud.proof-schema-expectations"
        );
        assert_eq!(catalog_u64(&catalog["version"]), 1);
        assert_eq!(
            catalog["term_groups"]
                .as_object()
                .expect(INVALID_CATALOG)
                .len(),
            1
        );
        assert_eq!(
            catalog["json_groups"]
                .as_object()
                .expect(INVALID_CATALOG)
                .len(),
            1
        );
        let cases = catalog_array(&catalog["cases"]);
        assert_eq!(cases.len(), CASE_IDS.len());
        for (index, expected_id) in CASE_IDS.iter().enumerate() {
            assert_eq!(catalog_text(&cases[index]["id"]), *expected_id);
        }
        catalog
    }

    fn load_schema_bindings(case_value: &CatalogValue) -> Vec<(String, &'static str)> {
        let source = catalog_array(&case_value["bindings"]);
        let mut bindings = Vec::with_capacity(source.len());
        for binding in source {
            assert_eq!(binding.as_object().expect(INVALID_CATALOG).len(), 3);
            let name = catalog_text(&binding["name"]);
            for (existing, _) in &bindings {
                assert_ne!(existing, name, "duplicate proof-schema binding name");
            }
            let symbol = catalog_text(&binding["symbol"]);
            let error = catalog_text(&binding["error"]);
            let value = std::str::from_utf8(proof_schema_symbol_bytes(symbol)).expect(error);
            bindings.push((name.to_owned(), value));
        }
        bindings
    }

    fn resolve_schema_binding(bindings: &[(String, &'static str)], name: &str) -> &'static str {
        for (binding_name, value) in bindings {
            if binding_name == name {
                return value;
            }
        }
        panic!("unknown proof-schema binding `{name}`");
    }

    fn resolve_schema_value(value: &CatalogValue, bindings: &[(String, &'static str)]) -> String {
        if let Some(literal) = value.as_str() {
            return literal.to_owned();
        }
        assert_eq!(value.as_object().expect(INVALID_CATALOG).len(), 1);
        if let Some(binding) = value.get("binding") {
            return resolve_schema_binding(bindings, catalog_text(binding)).to_owned();
        }
        if let Some(symbol) = value.get("symbol") {
            return proof_schema_symbol_u64(catalog_text(symbol)).to_string();
        }
        if let Some(json_u64) = value.get("json_u64") {
            let field = catalog_text(&json_u64["field"]);
            let number = proof_schema_symbol_u64(catalog_text(&json_u64["symbol"]));
            return format!("\"{field}\":{number}");
        }
        panic!("unknown proof-schema expected-value placeholder");
    }

    fn resolve_schema_u64(value: &CatalogValue) -> u64 {
        if let Some(literal) = value.as_u64() {
            literal
        } else {
            proof_schema_symbol_u64(catalog_text(&value["symbol"]))
        }
    }

    fn assert_schema_contains_values(
        schema: &str,
        values: &[CatalogValue],
        message: &CatalogValue,
        bindings: &[(String, &'static str)],
        trace: &mut [usize; 4],
    ) {
        for value in values {
            let required = resolve_schema_value(value, bindings);
            if let Some(fixed) = message.get("fixed") {
                let fixed = catalog_text(fixed);
                assert!(schema.contains(&required), "{fixed}");
            } else {
                let prefix = catalog_text(&message["prefix"]);
                if catalog_bool(&message["quoted"]) {
                    assert!(schema.contains(&required), "{prefix} `{required}`");
                } else {
                    assert!(schema.contains(&required), "{prefix} {required}");
                }
            }
            trace[0] += 1;
        }
    }

    #[cfg(feature = "json")]
    #[allow(clippy::too_many_lines)]
    fn assert_catalog_json_operations(
        catalog: &CatalogValue,
        schema_value: &CatalogValue,
        operations: &[CatalogValue],
        bindings: &[(String, &'static str)],
        trace: &mut [usize; 4],
    ) {
        for operation in operations {
            let op = catalog_text(&operation["op"]);
            if op == "group" {
                let group = catalog_text(&operation["group"]);
                let nested = catalog_array(&catalog["json_groups"][group]);
                assert_catalog_json_operations(catalog, schema_value, nested, bindings, trace);
                continue;
            }
            trace[3] += 1;
            match op {
                "object" => {
                    let pointer = catalog_text(&operation["pointer"]);
                    if let Some(context) = operation.get("context") {
                        assert_schema_object(schema_value, pointer, catalog_text(context));
                    } else {
                        let message = catalog_text(&operation["message"]);
                        schema_value
                            .pointer(pointer)
                            .expect(message)
                            .as_object()
                            .expect(message);
                    }
                }
                "string" => {
                    let pointer = catalog_text(&operation["pointer"]);
                    let field = catalog_text(&operation["field"]);
                    let expected = resolve_schema_value(&operation["expected"], bindings);
                    let section = schema_value.pointer(pointer).expect(INVALID_CATALOG);
                    if let Some(context) = operation.get("context") {
                        assert_schema_string_field(
                            section,
                            field,
                            &expected,
                            catalog_text(context),
                        );
                    } else {
                        let actual = match section.get(field) {
                            Some(value) => value.as_str(),
                            None => None,
                        };
                        let message = catalog_text(&operation["message"]);
                        assert_eq!(actual, Some(expected.as_str()), "{message}");
                    }
                }
                "u64" => {
                    let section = schema_value
                        .pointer(catalog_text(&operation["pointer"]))
                        .expect(INVALID_CATALOG);
                    assert_schema_u64_field(
                        section,
                        catalog_text(&operation["field"]),
                        resolve_schema_u64(&operation["expected"]),
                        catalog_text(&operation["context"]),
                    );
                }
                "bool" => {
                    let pointer = catalog_text(&operation["pointer"]);
                    let field = catalog_text(&operation["field"]);
                    let expected = catalog_bool(&operation["expected"]);
                    let section = schema_value.pointer(pointer).expect(INVALID_CATALOG);
                    if let Some(context) = operation.get("context") {
                        assert_schema_bool_field(section, field, expected, catalog_text(context));
                    } else {
                        let actual = match section.get(field) {
                            Some(value) => value.as_bool(),
                            None => None,
                        };
                        let message = catalog_text(&operation["message"]);
                        assert_eq!(actual, Some(expected), "{message}");
                    }
                }
                "string_array" => {
                    let pointer = catalog_text(&operation["pointer"]);
                    let field = catalog_text(&operation["field"]);
                    let missing = catalog_text(&operation["missing_error"]);
                    let actual_values = schema_value
                        .pointer(pointer)
                        .expect(INVALID_CATALOG)
                        .get(field)
                        .expect(missing)
                        .as_array()
                        .expect(missing);
                    let expected_values = catalog_array(&operation["expected"]);
                    let element_error = catalog_text(&operation["element_error"]);
                    let mut actual = Vec::with_capacity(actual_values.len());
                    let mut expected = Vec::with_capacity(expected_values.len());
                    for value in actual_values {
                        actual.push(value.as_str().expect(element_error));
                    }
                    for value in expected_values {
                        expected.push(catalog_text(value));
                    }
                    let mismatch = catalog_text(&operation["mismatch_error"]);
                    assert_eq!(actual, expected, "{mismatch}");
                }
                "distinct" => {
                    let section = schema_value
                        .pointer(catalog_text(&operation["pointer"]))
                        .expect(INVALID_CATALOG);
                    let left = match section.get(catalog_text(&operation["left"])) {
                        Some(value) => value.as_str(),
                        None => None,
                    };
                    let right = match section.get(catalog_text(&operation["right"])) {
                        Some(value) => value.as_str(),
                        None => None,
                    };
                    let message = catalog_text(&operation["message"]);
                    assert_ne!(left, right, "{message}");
                }
                "helper" => {
                    let helper = catalog_text(&operation["helper"]);
                    let context = catalog_text(&operation["context"]);
                    match helper {
                        "proof_key_commitment_domains" => {
                            let names = catalog_array(&operation["bindings"]);
                            assert_eq!(names.len(), 2, "proof-key helper arity drifted");
                            assert_soracloud_proof_key_commitment_domains(
                                schema_value,
                                catalog_text(&operation["pointer"]),
                                context,
                                resolve_schema_binding(bindings, catalog_text(&names[0])),
                                resolve_schema_binding(bindings, catalog_text(&names[1])),
                            );
                        }
                        "artifact_digest_domains" => {
                            let names = catalog_array(&operation["bindings"]);
                            assert_eq!(names.len(), 3, "artifact helper arity drifted");
                            assert_soracloud_artifact_digest_domains(
                                schema_value,
                                catalog_text(&operation["pointer"]),
                                context,
                                resolve_schema_binding(bindings, catalog_text(&names[0])),
                                resolve_schema_binding(bindings, catalog_text(&names[1])),
                                resolve_schema_binding(bindings, catalog_text(&names[2])),
                            );
                        }
                        "material_sections" => {
                            assert_soracloud_material_schema_sections(schema_value, context);
                        }
                        "execution_sections" => {
                            assert_soracloud_execution_schema_sections(schema_value, context);
                        }
                        "release_audit_sections" => {
                            assert_soracloud_release_audit_schema_sections(schema_value, context);
                        }
                        _ => panic!("unknown proof-schema helper `{helper}`"),
                    }
                }
                _ => panic!("unknown proof-schema JSON operation `{op}`"),
            }
        }
    }

    #[allow(clippy::too_many_lines)]
    fn assert_proof_schema_case(case: ProofSchemaCase) {
        let (index, schema_id, schema_bytes, utf8_error, expected_trace) = match case {
            ProofSchemaCase::InputAdmission => (
                0,
                "input_admission",
                SORACLOUD_FHE_INPUT_ADMISSION_PUBLIC_INPUTS_SCHEMA_V1,
                "input-admission proof schema is valid UTF-8",
                [38, 0, 0, 61],
            ),
            ProofSchemaCase::PublicKeyStatement => (
                1,
                "public_key",
                SORACLOUD_FHE_PUBLIC_KEY_PROOF_PUBLIC_INPUTS_SCHEMA_V1,
                "public-key proof schema is valid UTF-8",
                [28, 0, 0, 43],
            ),
            ProofSchemaCase::PublicKeyInput => (
                2,
                "public_key",
                SORACLOUD_FHE_PUBLIC_KEY_PROOF_PUBLIC_INPUTS_SCHEMA_V1,
                "public-key proof schema is valid UTF-8",
                [13, 0, 0, 29],
            ),
            ProofSchemaCase::BootstrapKey => (
                3,
                "bootstrap_key",
                SORACLOUD_FHE_BOOTSTRAP_KEY_PROOF_PUBLIC_INPUTS_SCHEMA_V1,
                "bootstrap-key proof schema is valid UTF-8",
                [40, 0, 0, 42],
            ),
            ProofSchemaCase::FullBootstrapMaterial => (
                4,
                "full_bootstrap_material",
                SORACLOUD_FHE_FULL_BOOTSTRAP_MATERIAL_PROOF_PUBLIC_INPUTS_SCHEMA_V1,
                "full-bootstrap material schema is valid UTF-8",
                [232, 1, 2, 5],
            ),
            ProofSchemaCase::FullBootstrapExecution => (
                5,
                "full_bootstrap_execution",
                SORACLOUD_FHE_FULL_BOOTSTRAP_EXECUTION_PROOF_PUBLIC_INPUTS_SCHEMA_V1,
                "full-bootstrap execution schema is valid UTF-8",
                [350, 2, 2, 6],
            ),
        };
        let schema = std::str::from_utf8(schema_bytes).expect(utf8_error);
        let catalog = parse_proof_schema_catalog();
        let case_value = &catalog_array(&catalog["cases"])[index];
        assert_eq!(catalog_text(&case_value["id"]), CASE_IDS[index]);
        assert_eq!(catalog_text(&case_value["schema"]), schema_id);
        assert_eq!(catalog_text(&case_value["schema_utf8_error"]), utf8_error);
        let bindings = load_schema_bindings(case_value);
        let mut trace = [0; 4];
        for step in catalog_array(&case_value["steps"]) {
            let op = catalog_text(&step["op"]);
            match op {
                "contains" => assert_schema_contains_values(
                    schema,
                    catalog_array(&step["values"]),
                    &step["message"],
                    &bindings,
                    &mut trace,
                ),
                "term_group" => {
                    let group = catalog_text(&step["group"]);
                    let values = catalog_array(&catalog["term_groups"][group]);
                    assert_schema_contains_values(
                        schema,
                        values,
                        &step["message"],
                        &bindings,
                        &mut trace,
                    );
                }
                "count" => {
                    let value = catalog_text(&step["value"]);
                    let expected = usize::try_from(catalog_u64(&step["expected"]))
                        .expect("proof-schema occurrence count fits usize");
                    let message = catalog_text(&step["message"]);
                    assert_eq!(schema.matches(value).count(), expected, "{message}");
                    trace[2] += 1;
                }
                "not_contains" => {
                    let value = catalog_text(&step["value"]);
                    let message = catalog_text(&step["message"]);
                    assert!(!schema.contains(value), "{message}");
                    trace[1] += 1;
                }
                "json" => {
                    #[cfg(feature = "json")]
                    {
                        let error = catalog_text(&step["error"]);
                        let schema_value: CatalogValue =
                            norito::json::from_slice(schema_bytes).expect(error);
                        assert_catalog_json_operations(
                            &catalog,
                            &schema_value,
                            catalog_array(&step["operations"]),
                            &bindings,
                            &mut trace,
                        );
                    }
                }
                _ => panic!("unknown proof-schema step `{op}`"),
            }
        }
        let expected_trace = if cfg!(feature = "json") {
            expected_trace
        } else {
            [expected_trace[0], expected_trace[1], expected_trace[2], 0]
        };
        assert_eq!(
            trace, expected_trace,
            "proof-schema assertion trace drifted"
        );
    }

    #[test]
    fn soracloud_fhe_public_input_schema_hashes_are_stable() {
        for (label, actual, direct) in [
            (
                "input admission",
                soracloud_fhe_input_admission_public_inputs_schema_hash_v1(),
                <[u8; 32]>::from(Hash::new(
                    SORACLOUD_FHE_INPUT_ADMISSION_PUBLIC_INPUTS_SCHEMA_V1,
                )),
            ),
            (
                "public-key proof",
                soracloud_fhe_public_key_proof_public_inputs_schema_hash_v1(),
                <[u8; 32]>::from(Hash::new(
                    SORACLOUD_FHE_PUBLIC_KEY_PROOF_PUBLIC_INPUTS_SCHEMA_V1,
                )),
            ),
            (
                "bootstrap-key proof",
                soracloud_fhe_bootstrap_key_proof_public_inputs_schema_hash_v1(),
                <[u8; 32]>::from(Hash::new(
                    SORACLOUD_FHE_BOOTSTRAP_KEY_PROOF_PUBLIC_INPUTS_SCHEMA_V1,
                )),
            ),
            (
                "full-bootstrap material proof",
                soracloud_fhe_full_bootstrap_material_proof_public_inputs_schema_hash_v1(),
                <[u8; 32]>::from(Hash::new(
                    SORACLOUD_FHE_FULL_BOOTSTRAP_MATERIAL_PROOF_PUBLIC_INPUTS_SCHEMA_V1,
                )),
            ),
            (
                "full-bootstrap execution proof",
                soracloud_fhe_full_bootstrap_execution_proof_public_inputs_schema_hash_v1(),
                <[u8; 32]>::from(Hash::new(
                    SORACLOUD_FHE_FULL_BOOTSTRAP_EXECUTION_PROOF_PUBLIC_INPUTS_SCHEMA_V1,
                )),
            ),
        ] {
            assert_eq!(actual, direct, "{label} schema hash helper drifted");
        }

        assert_eq!(
            hex::encode(soracloud_fhe_input_admission_public_inputs_schema_hash_v1()),
            "3a4ea767a17590fa97da2f481630673ca1f492c6ccddf982d37c203f31bb3f6b",
            "input admission public-input schema hash drifted"
        );
        assert_eq!(
            hex::encode(soracloud_fhe_public_key_proof_public_inputs_schema_hash_v1()),
            "c208cb0bd5df814bb7c2d382a288633e34f004dbd66832fd495659f861afb45f",
            "public-key proof public-input schema hash drifted"
        );
        assert_eq!(
            hex::encode(soracloud_fhe_bootstrap_key_proof_public_inputs_schema_hash_v1()),
            "47f9c35097833abe736254b49544d15fd3f47dd22abac78c0d5fbc46b69520a3",
            "bootstrap-key proof public-input schema hash drifted"
        );
        assert_eq!(
            hex::encode(soracloud_fhe_full_bootstrap_material_proof_public_inputs_schema_hash_v1()),
            "0273accdd8ff0242212a9695275baef1e441b40d6df6079bac4aeb557b5ae5e5",
            "full-bootstrap material proof public-input schema hash drifted"
        );
        assert_eq!(
            hex::encode(
                soracloud_fhe_full_bootstrap_execution_proof_public_inputs_schema_hash_v1()
            ),
            "2df6d711dfec113250c004dbf1904db999c07fc3f5dfcf7f53c17204538d1c1f",
            "full-bootstrap execution proof public-input schema hash drifted"
        );
    }

    #[test]
    #[allow(clippy::too_many_lines)]
    fn soracloud_fhe_input_admission_schema_advertises_backend() {
        assert_proof_schema_case(ProofSchemaCase::InputAdmission);
    }

    #[test]
    #[allow(clippy::too_many_lines)]
    fn soracloud_fhe_public_key_schema_advertises_statement_material() {
        assert_proof_schema_case(ProofSchemaCase::PublicKeyStatement);
    }

    #[test]
    #[allow(clippy::too_many_lines)]
    fn soracloud_fhe_public_key_schema_advertises_proof_input_material() {
        assert_proof_schema_case(ProofSchemaCase::PublicKeyInput);
    }

    #[test]
    #[expect(
        clippy::too_many_lines,
        reason = "schema golden test keeps audited contract terms inline"
    )]
    fn soracloud_fhe_bootstrap_key_schema_advertises_refresh_summary() {
        assert_proof_schema_case(ProofSchemaCase::BootstrapKey);
    }

    #[test]
    #[allow(clippy::too_many_lines)]
    fn soracloud_fhe_full_bootstrap_material_schema_advertises_statement_header() {
        assert_proof_schema_case(ProofSchemaCase::FullBootstrapMaterial);
    }

    #[test]
    #[expect(
        clippy::too_many_lines,
        reason = "schema golden test keeps audited contract terms inline"
    )]
    fn soracloud_fhe_full_bootstrap_execution_schema_advertises_witness_digest() {
        assert_proof_schema_case(ProofSchemaCase::FullBootstrapExecution);
    }

    #[test]
    fn soracloud_fhe_proof_validate_rejects_zero_prehash_statement_hashes() {
        let zero_statement = zero_prehash_statement_hash();

        let mut admission = sample_fhe_input_admission_proof();
        admission.statement_hash = zero_statement;
        let envelope =
            open_verify_envelope_with_statement(&admission.proof.proof.bytes, zero_statement);
        replace_fhe_input_admission_open_verify_envelope(&mut admission, &envelope);
        let err = admission
            .validate()
            .expect_err("input admission proof must reject zero statement sentinel");
        assert_zero_statement_hash_error(&err);

        let mut bootstrap = sample_fhe_bootstrap_key_proof();
        bootstrap.statement_hash = zero_statement;
        let envelope =
            open_verify_envelope_with_statement(&bootstrap.proof.proof.bytes, zero_statement);
        replace_fhe_bootstrap_key_open_verify_envelope(&mut bootstrap, &envelope);
        let err = bootstrap
            .validate()
            .expect_err("bootstrap-key proof must reject zero statement sentinel");
        assert_zero_statement_hash_error(&err);

        let mut material = sample_fhe_full_bootstrap_material_proof();
        material.statement_hash = zero_statement;
        let envelope =
            open_verify_envelope_with_statement(&material.proof.proof.bytes, zero_statement);
        replace_fhe_full_bootstrap_material_open_verify_envelope(&mut material, &envelope);
        let err = material
            .validate()
            .expect_err("full-bootstrap material proof must reject zero statement sentinel");
        assert_zero_statement_hash_error(&err);

        let mut execution = sample_fhe_full_bootstrap_execution_proof();
        execution.statement_hash = zero_statement;
        let envelope =
            open_verify_envelope_with_statement(&execution.proof.proof.bytes, zero_statement);
        replace_fhe_full_bootstrap_execution_open_verify_envelope(&mut execution, &envelope);
        let err = execution
            .validate()
            .expect_err("full-bootstrap execution proof must reject zero statement sentinel");
        assert_zero_statement_hash_error(&err);
    }

    #[test]
    #[allow(clippy::too_many_lines)]
    fn soracloud_fhe_proof_validate_rejects_textual_placeholder_native_envelope_only() {
        let placeholder_native = b"placeholder native STARK envelope".to_vec();

        let mut admission = sample_fhe_input_admission_proof();
        let envelope = open_verify_envelope_with_native_envelope_bytes(
            &admission.proof.proof.bytes,
            placeholder_native.clone(),
        );
        replace_fhe_input_admission_open_verify_envelope(&mut admission, &envelope);
        let err = admission
            .validate()
            .expect_err("input-admission proof must reject placeholder native envelope text");
        assert_native_envelope_error(&err, "placeholder or non-production text");

        let mut public_key = sample_fhe_public_key_proof();
        let envelope = open_verify_envelope_with_native_envelope_bytes(
            &public_key.proof.proof.bytes,
            placeholder_native.clone(),
        );
        replace_fhe_public_key_open_verify_envelope(&mut public_key, &envelope);
        let err = public_key
            .validate()
            .expect_err("public-key proof must reject placeholder native envelope text");
        assert_native_envelope_error(&err, "placeholder or non-production text");

        let mut bootstrap = sample_fhe_bootstrap_key_proof();
        let envelope = open_verify_envelope_with_native_envelope_bytes(
            &bootstrap.proof.proof.bytes,
            placeholder_native.clone(),
        );
        replace_fhe_bootstrap_key_open_verify_envelope(&mut bootstrap, &envelope);
        let err = bootstrap
            .validate()
            .expect_err("bootstrap-key proof must reject placeholder native envelope text");
        assert_native_envelope_error(&err, "placeholder or non-production text");

        let mut material = sample_fhe_full_bootstrap_material_proof();
        let envelope = open_verify_envelope_with_native_envelope_bytes(
            &material.proof.proof.bytes,
            placeholder_native.clone(),
        );
        replace_fhe_full_bootstrap_material_open_verify_envelope(&mut material, &envelope);
        let err = material.validate().expect_err(
            "full-bootstrap material proof must reject placeholder native envelope text",
        );
        assert_native_envelope_error(&err, "placeholder or non-production text");

        let mut binary_fragmented_material = sample_fhe_full_bootstrap_material_proof();
        let envelope = open_verify_envelope_with_native_envelope_bytes(
            &binary_fragmented_material.proof.proof.bytes,
            b"native verifier metadata\xffoperator your.proof payload".to_vec(),
        );
        replace_fhe_full_bootstrap_material_open_verify_envelope(
            &mut binary_fragmented_material,
            &envelope,
        );
        binary_fragmented_material.validate().expect(
            "full-bootstrap material proof must accept opaque binary native envelope bytes",
        );

        let mut marker_split_material = sample_fhe_full_bootstrap_material_proof();
        let envelope = open_verify_envelope_with_native_envelope_bytes(
            &marker_split_material.proof.proof.bytes,
            b"native verifier metadata operator your\xffproof payload".to_vec(),
        );
        replace_fhe_full_bootstrap_material_open_verify_envelope(
            &mut marker_split_material,
            &envelope,
        );
        marker_split_material.validate().expect(
            "full-bootstrap material proof must not collapse placeholder text across binary proof bytes",
        );

        let mut execution = sample_fhe_full_bootstrap_execution_proof();
        let envelope = open_verify_envelope_with_native_envelope_bytes(
            &execution.proof.proof.bytes,
            placeholder_native,
        );
        replace_fhe_full_bootstrap_execution_open_verify_envelope(&mut execution, &envelope);
        let err = execution.validate().expect_err(
            "full-bootstrap execution proof must reject placeholder native envelope text",
        );
        assert_native_envelope_error(&err, "placeholder or non-production text");

        let mut binary_decorated = sample_fhe_full_bootstrap_execution_proof();
        let envelope = open_verify_envelope_with_native_envelope_bytes(
            &binary_decorated.proof.proof.bytes,
            b"\x00\xff\x80replace before production native stark\x81\xfe\x00".to_vec(),
        );
        replace_fhe_full_bootstrap_execution_open_verify_envelope(&mut binary_decorated, &envelope);
        binary_decorated.validate().expect(
            "full-bootstrap execution proof must accept opaque binary native envelope bytes",
        );

        let mut binary_fragmented = sample_fhe_full_bootstrap_execution_proof();
        let envelope = open_verify_envelope_with_native_envelope_bytes(
            &binary_fragmented.proof.proof.bytes,
            b"native verifier metadata\xffoperator your.proof payload".to_vec(),
        );
        replace_fhe_full_bootstrap_execution_open_verify_envelope(
            &mut binary_fragmented,
            &envelope,
        );
        binary_fragmented
            .validate()
            .expect("full-bootstrap execution proof must accept binary native envelope fragments");

        let mut marker_split = sample_fhe_full_bootstrap_execution_proof();
        let envelope = open_verify_envelope_with_native_envelope_bytes(
            &marker_split.proof.proof.bytes,
            b"native verifier metadata operator your\xffproof payload".to_vec(),
        );
        replace_fhe_full_bootstrap_execution_open_verify_envelope(&mut marker_split, &envelope);
        marker_split.validate().expect(
            "full-bootstrap execution proof must not collapse placeholder text across binary proof bytes",
        );

        let mut blank_native = sample_fhe_full_bootstrap_execution_proof();
        let envelope = open_verify_envelope_with_native_envelope_bytes(
            &blank_native.proof.proof.bytes,
            b" \n\t\r\n".to_vec(),
        );
        replace_fhe_full_bootstrap_execution_open_verify_envelope(&mut blank_native, &envelope);
        let err = blank_native
            .validate()
            .expect_err("full-bootstrap execution proof must reject blank native envelope text");
        assert_native_envelope_error(&err, "blank");
    }

    #[test]
    fn soracloud_fhe_native_envelope_placeholder_scan_is_text_only() {
        for text in [
            b"placeholder native STARK envelope".as_slice(),
            b"replace-before-production native stark",
            b"operator YOUR.proof payload",
            b"todo pending",
            b"draft only",
        ] {
            assert!(
                soracloud_fhe_stark_native_envelope_bytes_are_placeholder_text(text),
                "textual native envelope placeholder must be detected: {text:?}"
            );
        }

        for binary in [
            b"\0placeholder native STARK envelope".as_slice(),
            b"native verifier metadata\xffoperator your.proof payload",
            b"todo\xffpending",
            b"\x80replace before production native stark",
        ] {
            assert!(
                !soracloud_fhe_stark_native_envelope_bytes_are_placeholder_text(binary),
                "opaque binary native envelope bytes must not be scanned as text: {binary:?}"
            );
        }
    }

    #[test]
    fn fhe_input_admission_proof_validate_requires_vk_commitment_and_matching_envelope_hash() {
        let mut admission = sample_fhe_input_admission_proof();
        admission.proof.vk_commitment = None;

        let err = admission
            .validate()
            .expect_err("missing vk_commitment must be rejected");
        assert_soracloud_invalid_field(&err, "proof.vk_commitment");

        admission.proof.vk_commitment = Some([0x42; 32]);
        admission.proof.envelope_hash = None;
        let err = admission
            .validate()
            .expect_err("missing envelope hash must be rejected");
        assert_soracloud_invalid_field(&err, "proof.envelope_hash");

        admission.proof.envelope_hash =
            Some(<[u8; 32]>::from(Hash::new(&admission.proof.proof.bytes)));
        admission
            .validate()
            .expect("matching envelope hash must be accepted");

        let mut forged_commitment = admission.clone();
        forged_commitment.proof.vk_commitment = Some([0x24; 32]);
        let err = forged_commitment
            .validate()
            .expect_err("forged vk_commitment must be rejected");
        assert_soracloud_invalid_field(&err, "proof.vk_commitment");

        let mut forged_hash = admission.proof.envelope_hash.expect("matching hash");
        forged_hash[0] ^= 0x01;
        admission.proof.envelope_hash = Some(forged_hash);
        let err = admission
            .validate()
            .expect_err("forged envelope hash must be rejected");
        assert_soracloud_invalid_field(&err, "proof");
    }

    #[test]
    fn fhe_input_admission_proof_validate_requires_public_key_and_ciphertext_digests() {
        let mut missing_public_key = sample_fhe_input_admission_proof();
        missing_public_key.public_key = None;
        let err = missing_public_key
            .validate()
            .expect_err("input-admission proof must carry the ciphertext public key");
        assert_soracloud_invalid_field(&err, "public_key");

        let mut all_zero_public_key = sample_fhe_input_admission_proof();
        let params = ram_lfe_bfv_parameters_v1();
        let degree = usize::from(params.polynomial_degree);
        all_zero_public_key.public_key = Some(BfvPublicKey {
            b: vec![0; degree],
            a: vec![0; degree],
        });
        let err = all_zero_public_key
            .validate()
            .expect_err("input-admission proof must reject inert all-zero public keys");
        assert_soracloud_invalid_field(&err, "public_key");
        assert!(
            err.to_string().contains("all zero"),
            "unexpected error: {err}"
        );

        let mut empty_digests = sample_fhe_input_admission_proof();
        empty_digests.ciphertext_proof_statement_digests.clear();
        let err = empty_digests
            .validate()
            .expect_err("input-admission proof must carry at least one ciphertext digest");
        assert_soracloud_invalid_field(&err, "ciphertext_proof_statement_digests");

        let mut too_many_digests = sample_fhe_input_admission_proof();
        too_many_digests.ciphertext_proof_statement_digests =
            vec![sample_hash(11); RAM_LFE_BFV_IDENTIFIER_SLOT_COUNT + 1];
        let err = too_many_digests
            .validate()
            .expect_err("input-admission proof must cap ciphertext digest count");
        assert_soracloud_invalid_field(&err, "ciphertext_proof_statement_digests");

        let mut zero_digest = sample_fhe_input_admission_proof();
        zero_digest.ciphertext_proof_statement_digests = vec![zero_prehash_statement_hash()];
        let err = zero_digest
            .validate()
            .expect_err("input-admission proof must reject all-zero ciphertext digests");
        assert_zero_prehash_digest_error(&err, "ciphertext_proof_statement_digests");
    }

    #[test]
    fn fhe_input_admission_proof_validate_rejects_over_capacity_bounds() {
        let mut exact = sample_fhe_input_admission_proof();
        exact.residual_multiple_bound = u128::MAX;
        exact.bound_mode = BfvCiphertextBoundModeV1::ExactResidualMultiple;
        let err = exact
            .validate()
            .expect_err("over-capacity exact residual bound must be rejected");
        assert_soracloud_invalid_field(&err, "residual_multiple_bound");
        assert!(
            err.to_string().contains("exact residual"),
            "unexpected error: {err}"
        );

        let mut bounded = sample_fhe_input_admission_proof();
        bounded.residual_multiple_bound = u128::MAX;
        bounded.bound_mode = BfvCiphertextBoundModeV1::BoundedNoise;
        let err = bounded
            .validate()
            .expect_err("over-capacity bounded-noise bound must be rejected");
        assert_soracloud_invalid_field(&err, "residual_multiple_bound");
        assert!(
            err.to_string().contains("bounded-noise"),
            "unexpected error: {err}"
        );
    }

    #[test]
    fn fhe_input_admission_proof_validate_preflights_attachment_metadata_before_bounds() {
        let mut wrong_backend = sample_fhe_input_admission_proof();
        wrong_backend.residual_multiple_bound = u128::MAX;
        wrong_backend.proof.proof.backend = "stark/fri/other".into();
        let err = wrong_backend
            .validate()
            .expect_err("proof backend mismatch must be rejected before bound capacity");
        assert_soracloud_invalid_field(&err, "proof.proof.backend");

        let mut wrong_vk_backend = sample_fhe_input_admission_proof();
        wrong_vk_backend.residual_multiple_bound = u128::MAX;
        wrong_vk_backend.proof.vk_ref.backend = "stark/fri/other".into();
        let err = wrong_vk_backend
            .validate()
            .expect_err("verifier-key backend mismatch must be rejected before bound capacity");
        assert_soracloud_invalid_field(&err, "proof.vk_ref.backend");

        let mut wrong_vk_ref = sample_fhe_input_admission_proof();
        wrong_vk_ref.residual_multiple_bound = u128::MAX;
        wrong_vk_ref.proof.vk_ref.name = "soracloud_fhe_input_admission_alias_v1".to_string();
        let err = wrong_vk_ref
            .validate()
            .expect_err("verifier id metadata must be rejected before bound capacity");
        assert_soracloud_invalid_field(&err, "proof.vk_ref.name");

        let mut missing_vk_commitment = sample_fhe_input_admission_proof();
        missing_vk_commitment.residual_multiple_bound = u128::MAX;
        missing_vk_commitment.proof.vk_commitment = None;
        let err = missing_vk_commitment
            .validate()
            .expect_err("verifier-key commitment metadata must be rejected before bound capacity");
        assert_soracloud_invalid_field(&err, "proof.vk_commitment");

        let mut missing_envelope_hash = sample_fhe_input_admission_proof();
        missing_envelope_hash.residual_multiple_bound = u128::MAX;
        missing_envelope_hash.proof.envelope_hash = None;
        let err = missing_envelope_hash
            .validate()
            .expect_err("envelope hash metadata must be rejected before bound capacity");
        assert_soracloud_invalid_field(&err, "proof.envelope_hash");
    }

    #[test]
    #[allow(clippy::too_many_lines)]
    fn fhe_input_admission_proof_validate_rejects_open_verify_envelope_drift() {
        let sample = sample_fhe_input_admission_proof();
        let envelope = norito::decode_from_bytes::<OpenVerifyEnvelope>(&sample.proof.proof.bytes)
            .expect("decode sample OpenVerifyEnvelope");

        let mut malformed = sample.clone();
        malformed.proof.proof.bytes = vec![0xA5];
        malformed.proof.envelope_hash =
            Some(<[u8; 32]>::from(Hash::new(&malformed.proof.proof.bytes)));
        let err = malformed
            .validate()
            .expect_err("malformed OpenVerify bytes must be rejected");
        assert_soracloud_invalid_field(&err, "proof.proof.bytes");

        let mut wrong_backend = sample.clone();
        let mut wrong_backend_envelope = envelope.clone();
        wrong_backend_envelope.backend = BackendTag::Halo2IpaPasta;
        replace_fhe_input_admission_open_verify_envelope(
            &mut wrong_backend,
            &wrong_backend_envelope,
        );
        let err = wrong_backend
            .validate()
            .expect_err("OpenVerify backend drift must be rejected");
        assert_soracloud_invalid_field(&err, "proof.proof.bytes");

        let mut wrong_circuit = sample.clone();
        let mut wrong_circuit_envelope = envelope.clone();
        wrong_circuit_envelope.circuit_id = "soracloud_fhe_input_admission_v2".to_string();
        replace_fhe_input_admission_open_verify_envelope(
            &mut wrong_circuit,
            &wrong_circuit_envelope,
        );
        let err = wrong_circuit
            .validate()
            .expect_err("OpenVerify circuit id drift must be rejected");
        assert_soracloud_invalid_field(&err, "proof.proof.bytes");
        assert!(
            err.to_string()
                .contains("OpenVerifyEnvelope circuit id must be canonical v1"),
            "unexpected error: {err}"
        );

        let open_proof = norito::decode_from_bytes::<StarkFriOpenProofV1>(&envelope.proof_bytes)
            .expect("decode sample STARK public-input wrapper");

        let mut wrong_wrapper_version = sample.clone();
        let mut wrong_wrapper_version_envelope = envelope.clone();
        let mut version_drift = open_proof.clone();
        version_drift.version = 2;
        wrong_wrapper_version_envelope.proof_bytes =
            norito::to_bytes(&version_drift).expect("encode version-drifted STARK wrapper");
        replace_fhe_input_admission_open_verify_envelope(
            &mut wrong_wrapper_version,
            &wrong_wrapper_version_envelope,
        );
        let err = wrong_wrapper_version
            .validate()
            .expect_err("STARK wrapper version drift must be rejected");
        assert_soracloud_invalid_field(&err, "proof.proof.bytes");

        let mut empty_native_envelope = sample.clone();
        let mut empty_native_open_verify = envelope.clone();
        let mut empty_native_proof = open_proof.clone();
        empty_native_proof.envelope_bytes.clear();
        empty_native_open_verify.proof_bytes =
            norito::to_bytes(&empty_native_proof).expect("encode empty-native STARK wrapper");
        replace_fhe_input_admission_open_verify_envelope(
            &mut empty_native_envelope,
            &empty_native_open_verify,
        );
        let err = empty_native_envelope
            .validate()
            .expect_err("empty native STARK envelope bytes must be rejected");
        assert_soracloud_invalid_field(&err, "proof.proof.bytes");
        assert!(
            err.to_string().contains("native envelope bytes"),
            "unexpected error: {err}"
        );

        let mut all_zero_native_envelope = sample.clone();
        let mut all_zero_native_open_verify = envelope.clone();
        let mut all_zero_native_proof = open_proof.clone();
        all_zero_native_proof.envelope_bytes = vec![0; 32];
        all_zero_native_open_verify.proof_bytes =
            norito::to_bytes(&all_zero_native_proof).expect("encode all-zero STARK wrapper");
        replace_fhe_input_admission_open_verify_envelope(
            &mut all_zero_native_envelope,
            &all_zero_native_open_verify,
        );
        let err = all_zero_native_envelope
            .validate()
            .expect_err("all-zero native STARK envelope bytes must be rejected");
        assert_soracloud_invalid_field(&err, "proof.proof.bytes");
        assert!(
            err.to_string().contains("all-zero"),
            "unexpected error: {err}"
        );

        let mut wrong_statement = sample.clone();
        let mut wrong_statement_envelope = envelope.clone();
        let mut statement_drift = open_proof;
        statement_drift.public_inputs = vec![vec![<[u8; Hash::LENGTH]>::from(sample_hash(99))]];
        wrong_statement_envelope.proof_bytes =
            norito::to_bytes(&statement_drift).expect("encode statement-drifted STARK wrapper");
        replace_fhe_input_admission_open_verify_envelope(
            &mut wrong_statement,
            &wrong_statement_envelope,
        );
        let err = wrong_statement
            .validate()
            .expect_err("STARK wrapper statement drift must be rejected");
        assert_soracloud_invalid_field(&err, "proof.proof.bytes");

        let mut wrong_schema = sample;
        let mut wrong_schema_envelope = envelope;
        wrong_schema_envelope.public_inputs =
            b"soracloud:fhe-input-admission:public-inputs:v2".to_vec();
        replace_fhe_input_admission_open_verify_envelope(&mut wrong_schema, &wrong_schema_envelope);
        let err = wrong_schema
            .validate()
            .expect_err("OpenVerify public-input schema drift must be rejected");
        assert_soracloud_invalid_field(&err, "proof.proof.bytes");
    }
