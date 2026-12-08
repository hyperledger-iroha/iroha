//! Export stock, origin-signed receive-credit records and return a verified QC over one loopback stream.
//! Run with --features dev-tools,iroha-core-tests. Uses only the public fixture committee.
use std::{
    env, fs,
    io::{Read, Write},
    net::{Ipv4Addr, TcpListener},
    path::Path,
    time::Duration,
};

use iroha_core::{
    NetworkMessage,
    sumeragi::{net::SumeragiFrame, test_chain::fixture_keys},
};
use iroha_data_model::sumeragi_finality::ConsensusSchedule;
use iroha_model_base::peer::PeerId;
use iroha_p2p::network::{link_record_for_test, signed_link_record_for_test};
use iroha_sumeragi::message::WireMessage;

fn export(stock: &Path, votes: &Path, out: &Path, origin_seat: usize, recipient: usize) {
    fs::create_dir_all(out).unwrap();
    let bytes = fs::read(stock.join("fresh-proposal/message.nrt")).unwrap();
    let WireMessage::Proposal(original) = WireMessage::decode(&bytes, bytes.len()).unwrap() else {
        panic!("expected signed original")
    };
    let schedule: ConsensusSchedule =
        norito::codec::decode_adaptive(&fs::read(stock.join("consensus-schedule.bare")).unwrap())
            .unwrap();
    let slot = schedule.ready(original.proposal.height).unwrap();
    let keys = fixture_keys();
    let origin_key = slot.epoch.committee[origin_seat].validator.public_key();
    let origin = keys.iter().find(|k| k.public_key() == origin_key).unwrap();
    let target = PeerId::from(
        slot.epoch.committee[recipient]
            .validator
            .public_key()
            .clone(),
    );
    let instance = original.proposal.instance;
    let save = |name: &str, bytes: Vec<u8>| {
        let message = WireMessage::decode(&bytes, bytes.len()).unwrap();
        assert_eq!(message.instance(), &instance);
        let payload = NetworkMessage::Sumeragi(SumeragiFrame::new(instance, bytes).into());
        let record =
            signed_link_record_for_test(origin, Some(target.clone()), payload.clone()).unwrap();
        fs::write(out.join(name), record).unwrap();
        if name == "proposal.nrt" {
            let broadcast = signed_link_record_for_test(origin, None, payload.clone()).unwrap();
            fs::write(out.join("broadcast-proposal.nrt"), broadcast).unwrap();
        }
        let link = link_record_for_test(
            PeerId::from(origin_key.clone()),
            Some(target.clone()),
            payload,
        )
        .unwrap();
        fs::write(out.join(format!("unsigned-{name}")), link).unwrap();
    };
    save("proposal.nrt", bytes);
    save(
        "bad-proposal.nrt",
        fs::read(stock.join("fresh-proposal/bad-signature.nrt")).unwrap(),
    );
    for entry in fs::read_dir(votes).unwrap() {
        let path = entry.unwrap().path();
        let data = fs::read(&path).unwrap();
        if WireMessage::decode(&data, data.len()).is_ok() {
            save(path.file_name().unwrap().to_str().unwrap(), data);
        }
    }
}

fn serve(stream: &Path, expected: &Path) {
    let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
    println!("{}", listener.local_addr().unwrap().port());
    std::io::stdout().flush().unwrap();
    let (mut socket, peer) = listener.accept().unwrap();
    assert!(peer.ip().is_loopback());
    socket
        .set_read_timeout(Some(Duration::from_secs(45)))
        .unwrap();
    socket
        .set_write_timeout(Some(Duration::from_secs(45)))
        .unwrap();
    socket.write_all(&fs::read(stream).unwrap()).unwrap();
    socket.shutdown(std::net::Shutdown::Write).unwrap();
    let mut answer = Vec::new();
    socket.take(513).read_to_end(&mut answer).unwrap();
    let expected = fs::read(expected).unwrap();
    assert!(matches!(
        WireMessage::decode(&answer, 512).unwrap(),
        WireMessage::Qc(_)
    ));
    assert_eq!(answer, expected);
}

fn main() {
    let args: Vec<_> = env::args().collect();
    match args.as_slice() {
        [_, cmd, stock, votes, out, from, to] if cmd == "export" => export(
            stock.as_ref(),
            votes.as_ref(),
            out.as_ref(),
            from.parse().unwrap(),
            to.parse().unwrap(),
        ),
        [_, cmd, stream, expected] if cmd == "serve" => serve(stream.as_ref(), expected.as_ref()),
        _ => panic!("export STOCK VOTES OUT ORIGIN_SEAT TARGET_SEAT | serve STREAM EXPECTED_QC"),
    }
}
