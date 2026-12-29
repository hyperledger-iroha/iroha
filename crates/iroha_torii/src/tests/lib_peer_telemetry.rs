#[cfg(all(test, feature = "app_api", feature = "telemetry"))]
mod peer_telemetry_tests {
    use std::{collections::HashSet, str::FromStr};

    use iroha_data_model::peer::Peer;
    use tokio::sync::watch;

    use super::{OnlinePeersProvider, collect_peer_urls};
    use crate::telemetry::peers::ToriiUrl;
    use crate::tests_runtime_handlers::checked_torii_test_ed25519_keypair;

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

    torii_logical_case!(#[test] sync torii_case_0006, "collect_peer_urls_requires_configured_urls", "fa446a9ff7394384b520fde70a97a552048f4bdb9a7a1b1d763c14ab091d3bd3", "cf9b63f8f033b28378e22fddfee9d95df78c0e4eeb0263093fcef144e4246449", "e10cc778179b2e14d257441332ca663c00c423c99c2303e616d7b7c97f719774", 1 => { let (tx, rx) = watch::channel(HashSet::new()); let provider = OnlinePeersProvider::new(rx); let peer_a = Peer::new( "127.0.0.1:1337".parse().expect("valid socket address"), checked_torii_test_ed25519_keypair( 0xfe, "derive peer telemetry first peer fixture key", ) .public_key() .clone(), ); let peer_b = Peer::new( "10.0.0.5:8080".parse().expect("valid socket address"), checked_torii_test_ed25519_keypair( 0xff, "derive peer telemetry second peer fixture key", ) .public_key() .clone(), ); tx.send(HashSet::from([peer_a.clone(), peer_b.clone()])) .expect("watch update should succeed"); let urls = collect_peer_urls(&provider, &[]); assert!( urls.is_empty(), "no configured URLs means no peer telemetry" ); });

    torii_logical_case!(#[test] sync torii_case_0007, "collect_peer_urls_prefers_configured_urls", "fa446a9ff7394384b520fde70a97a552048f4bdb9a7a1b1d763c14ab091d3bd3", "10db44da7fefce6f210138b9297022bcbffb567daa0392edec2d948510e95072", "a40d49d98edc1054069ae52c4e2d993a914eb4d75f3f68c063c786c7488ba319", 1 => { let (tx, rx) = watch::channel(HashSet::new()); let provider = OnlinePeersProvider::new(rx); let peer = Peer::new( "127.0.0.1:1337".parse().expect("valid socket address"), checked_torii_test_ed25519_keypair( 0xfd, "derive peer telemetry configured peer fixture key", ) .public_key() .clone(), ); tx.send(HashSet::from([peer])) .expect("watch update should succeed"); let configured = vec![ ToriiUrl::from_str("http://127.0.0.1:8080").expect("valid torii url"), ToriiUrl::from_str("http://127.0.0.1:8080").expect("duplicate torii url"), ToriiUrl::from_str("http://127.0.0.1:8081").expect("valid torii url"), ]; let mut expected = configured.clone(); expected.sort(); expected.dedup(); let urls = collect_peer_urls(&provider, &configured); assert_eq!( urls, expected, "configured URLs should override peer-derived telemetry targets" ); });
}
