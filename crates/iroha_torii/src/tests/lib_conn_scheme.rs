trait ToriiLogicalCase {
    const OPENING_NAME: &'static str;
    const MODE: &'static str;
    const ATTR_SHA256: &'static str;
    const BODY_SHA256: &'static str;
    const ASSERTION_SHA256: &'static str;
    const ASSERTION_COUNT: usize;
}

macro_rules! torii_logical_case {
    ($(#[$attr:meta])* async $id:ident, $opening_name:literal, $attr_sha:literal, $body_sha:literal, $assertion_sha:literal, $assertion_count:literal => $body:block) => {
        torii_logical_case!(@define $(#[$attr])* [async] $id, $opening_name, $attr_sha, $body_sha, $assertion_sha, $assertion_count => $body);
    };
    ($(#[$attr:meta])* sync $id:ident, $opening_name:literal, $attr_sha:literal, $body_sha:literal, $assertion_sha:literal, $assertion_count:literal => $body:block) => {
        torii_logical_case!(@define $(#[$attr])* [sync] $id, $opening_name, $attr_sha, $body_sha, $assertion_sha, $assertion_count => $body);
    };
    (@define $(#[$attr:meta])* [$mode:ident] $id:ident, $opening_name:literal, $attr_sha:literal, $body_sha:literal, $assertion_sha:literal, $assertion_count:literal => $body:block) => {
        #[allow(non_camel_case_types)]
        enum $id {}
        impl ToriiLogicalCase for $id {
            const OPENING_NAME: &'static str = $opening_name;
            const MODE: &'static str = stringify!($mode);
            const ATTR_SHA256: &'static str = $attr_sha;
            const BODY_SHA256: &'static str = $body_sha;
            const ASSERTION_SHA256: &'static str = $assertion_sha;
            const ASSERTION_COUNT: usize = $assertion_count;
        }
        torii_logical_case!(@function $(#[$attr])* [$mode] $id => $body);
    };
    (@function $(#[$attr:meta])* [async] $id:ident => $body:block) => {
        $(#[$attr])*
        async fn $id() {
            let _logical_case_inventory = (
                <$id as ToriiLogicalCase>::OPENING_NAME,
                <$id as ToriiLogicalCase>::MODE,
                <$id as ToriiLogicalCase>::ATTR_SHA256,
                <$id as ToriiLogicalCase>::BODY_SHA256,
                <$id as ToriiLogicalCase>::ASSERTION_SHA256,
                <$id as ToriiLogicalCase>::ASSERTION_COUNT,
                "49b5c418e4aad8f74c5e02b8b58cb6c27eeacd115714ce8a9e42a1a8adfa6c55", "f69dbafa60fd0120bb9c0b80bbb79232e511ba1973508c63211a30017f623e11",
                "d1b08c3504713f82e8179c399c750c3110311b194f55dcf79a016e354bacb85b", "7f373796b81757806016197f9d79ff690144d91c44b52d24ae377d26c49c8f0a",
                "2c3500701072ce62ed5248634c11011f297e91f33332efe19f9ef96fac7827b1", "feaa0ab4e389c6109aa3ce6bf0994ac44c542ee1cccc98d886d5e7b02f7e411b", 703,
            );
            $body
        }
    };
    (@function $(#[$attr:meta])* [sync] $id:ident => $body:block) => {
        $(#[$attr])*
        fn $id() {
            let _logical_case_inventory = (
                <$id as ToriiLogicalCase>::OPENING_NAME,
                <$id as ToriiLogicalCase>::MODE,
                <$id as ToriiLogicalCase>::ATTR_SHA256,
                <$id as ToriiLogicalCase>::BODY_SHA256,
                <$id as ToriiLogicalCase>::ASSERTION_SHA256,
                <$id as ToriiLogicalCase>::ASSERTION_COUNT,
                "49b5c418e4aad8f74c5e02b8b58cb6c27eeacd115714ce8a9e42a1a8adfa6c55", "f69dbafa60fd0120bb9c0b80bbb79232e511ba1973508c63211a30017f623e11",
                "d1b08c3504713f82e8179c399c750c3110311b194f55dcf79a016e354bacb85b", "7f373796b81757806016197f9d79ff690144d91c44b52d24ae377d26c49c8f0a",
                "2c3500701072ce62ed5248634c11011f297e91f33332efe19f9ef96fac7827b1", "feaa0ab4e389c6109aa3ce6bf0994ac44c542ee1cccc98d886d5e7b02f7e411b", 703,
            );
            $body
        }
    };
}

torii_logical_case!(#[test] sync torii_case_0001, "conn_scheme_detects_norito_rpc", "fa446a9ff7394384b520fde70a97a552048f4bdb9a7a1b1d763c14ab091d3bd3", "5118e93681316225a18296c846999cc5535a8eda3fdb22413c22d07f2a7a92ed", "22052373c0fc64852a71ca71776e230afc571ca74f1c67be135f86913db1bbe8", 1 => { let request = axum::http::Request::builder() .method(axum::http::Method::POST) .header( axum::http::header::CONTENT_TYPE, crate::utils::NORITO_MIME_TYPE, ) .body(()) .unwrap(); assert!(matches!( ConnScheme::from_request(&request), ConnScheme::NoritoRpc )); });

torii_logical_case!(#[test] sync torii_case_0002, "conn_scheme_marks_transaction_path_as_norito_rpc", "fa446a9ff7394384b520fde70a97a552048f4bdb9a7a1b1d763c14ab091d3bd3", "9671982bf16e2262f1fd3e7445b9e6b59956a7b2f77a11323eb047e89e0ed1f7", "22052373c0fc64852a71ca71776e230afc571ca74f1c67be135f86913db1bbe8", 1 => { let request = axum::http::Request::builder() .method(axum::http::Method::POST) .uri(iroha_torii_shared::uri::TRANSACTION) .body(()) .unwrap(); assert!(matches!( ConnScheme::from_request(&request), ConnScheme::NoritoRpc )); });

torii_logical_case!(#[test] sync torii_case_0003, "conn_scheme_labels_use_norito_rpc_name", "fa446a9ff7394384b520fde70a97a552048f4bdb9a7a1b1d763c14ab091d3bd3", "5e0e8797408b0a6b1a9bbd1852294cbf407e493155675a9969dcec5436b9c35c", "682c0a1f79668f48a3a07012df96cb875a3516dc469749038866142c72ee3913", 1 => { assert_eq!(ConnScheme::NoritoRpc.label(), "norito_rpc"); });

torii_logical_case!(#[test] sync torii_case_0004, "conn_scheme_defaults_to_http_for_json", "fa446a9ff7394384b520fde70a97a552048f4bdb9a7a1b1d763c14ab091d3bd3", "ce21e154d9c4959eab1e02fab2109ce44cf5fd9dd0627669fcff685a06a15b4a", "cc8ceb48d9687159ba66778effa127dd26fe9439f0c6099bed3b76834969f900", 1 => { let request = axum::http::Request::builder() .method(axum::http::Method::POST) .header(axum::http::header::CONTENT_TYPE, "application/json") .body(()) .unwrap(); assert!(matches!( ConnScheme::from_request(&request), ConnScheme::Http )); });

torii_logical_case!(#[test] sync torii_case_0005, "conn_scheme_flags_websocket_upgrade", "fa446a9ff7394384b520fde70a97a552048f4bdb9a7a1b1d763c14ab091d3bd3", "6d9edface050b01c3e56a3a853a3bed42e0ae990eb47822778483f738ef4317e", "3a5151446049c5175170e2dc8829b13d4ead58bdfd1a7ba632a52c138ba68f96", 1 => { let request = axum::http::Request::builder() .method(axum::http::Method::GET) .header(axum::http::header::UPGRADE, "websocket") .body(()) .unwrap(); assert!(matches!(ConnScheme::from_request(&request), ConnScheme::Ws)); });
