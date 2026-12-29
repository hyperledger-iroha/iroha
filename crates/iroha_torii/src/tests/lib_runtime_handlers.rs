#[cfg(all(test, feature = "app_api"))]
pub(crate) mod tests_runtime_handlers {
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

    // Textual chunks remain in this module, preserving every item namespace.
    include!("lib_runtime_handlers/part_1.rs");
    include!("lib_runtime_handlers/part_2.rs");
    include!("lib_runtime_handlers/part_3.rs");
    include!("lib_runtime_handlers/part_4.rs");
    include!("lib_runtime_handlers/part_5.rs");
    include!("lib_runtime_handlers/part_6.rs");
    include!("lib_runtime_handlers/part_7.rs");
    include!("lib_runtime_handlers/part_8.rs");
    include!("lib_runtime_handlers/sccp_auth_helpers.rs");
    include!("lib_runtime_handlers/part_9.rs");
}
