use super::*;

#[test]
fn streaming_soravpn_rejects_empty_spool_dir() {
    let mut emitter = Emitter::<ParseError>::new();
    let config = StreamingSoravpn {
        provision_spool_dir: WithOrigin::inline(PathBuf::new()),
        provision_spool_max_bytes: WithOrigin::inline(Bytes(0)),
    };

    assert!(config.parse(&mut emitter).is_none());
    let err = emitter
        .into_result()
        .expect_err("empty spool dir must be rejected");
    let debug = format!("{err:?}");
    assert!(
        debug.contains("streaming.soravpn.provision_spool_dir"),
        "unexpected error payload: {debug}"
    );
}
