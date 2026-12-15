//! Randomised stream-layer soak: arbitrary sizes, join points, loss and lane subsets.
#![allow(clippy::cast_possible_truncation)]

use iroha_petal::lanes::{Lane, decode_lane};
use iroha_petal::prng::Xorshift32;
use iroha_petal::stream::{
    AssemblerLimits, StreamAssembler, StreamEncoder, parse_atom_lane, parse_d_lane,
};

fn feed(assembler: &mut StreamAssembler, encoder: &StreamEncoder, frame: u16, lanes: &[Lane]) {
    let words = encoder.words(frame);
    for lane in lanes {
        let data = decode_lane(*lane, words.lane(*lane), &[]).expect("clean lane decodes");
        match lane {
            Lane::D => assembler.push_d_lane(&parse_d_lane(&data).expect("d lane")),
            _ => assembler.push_atoms(&parse_atom_lane(*lane, &data).expect("atoms")),
        }
    }
}

#[test]
fn random_streams_always_complete_and_never_deliver_wrong_data() {
    let mut rng = Xorshift32::new(0xC0FF_EE11);
    for trial in 0..400 {
        // sizes cover K = 1, a few atoms, and a few hundred atoms
        let len = match trial % 8 {
            0 => 1 + (rng.next_u32() % 16) as usize,
            1 => 17 + (rng.next_u32() % 100) as usize,
            _ => 1 + (rng.next_u32() % 3_000) as usize,
        };
        let payload: Vec<u8> = (0..len).map(|_| rng.next_byte()).collect();
        let kind = rng.next_byte();
        let encoder = StreamEncoder::new(&payload, kind).expect("encoder");
        let loss_percent = rng.next_u32() % 70;
        let lanes: &[Lane] = match rng.next_u32() % 5 {
            0 => &[Lane::Field(2)],
            1 => &[Lane::D, Lane::Field(0)],
            2 => &[Lane::Field(1), Lane::Field(3), Lane::D],
            _ => &Lane::ALL,
        };
        let mut assembler = StreamAssembler::new(AssemblerLimits::default());
        let mut frame = (rng.next_u32() & 0xFFFF) as u16;
        let mut shown = 0u32;
        while !assembler.progress().complete {
            if rng.next_u32() % 100 >= loss_percent {
                feed(&mut assembler, &encoder, frame, lanes);
            }
            frame = frame.wrapping_add(1);
            shown += 1;
            let budget = 40 + 8 * (len as u32 / 13 + 2) * 100 / (100 - loss_percent);
            assert!(
                shown < budget,
                "trial {trial}: {len} bytes, loss {loss_percent} %, lanes {lanes:?} exceeded {budget} frames"
            );
        }
        let done = assembler.take_completed().expect("complete");
        assert_eq!(done.payload, payload, "trial {trial}");
        assert_eq!(done.meta.kind, kind);
    }
}

#[test]
fn counter_wraparound_keeps_atom_ids_consistent() {
    let payload: Vec<u8> = (0..2_000u32).map(|i| (i * 7 + 3) as u8).collect();
    let encoder = StreamEncoder::new(&payload, 1).expect("encoder");
    let mut assembler = StreamAssembler::new(AssemblerLimits::default());
    // start a few frames before the 16-bit counter wraps and run across it
    let mut frame = 65_530u16;
    for _ in 0..200 {
        feed(&mut assembler, &encoder, frame, &Lane::ALL);
        frame = frame.wrapping_add(1);
        if assembler.progress().complete {
            break;
        }
    }
    assert_eq!(
        assembler.take_completed().expect("complete").payload,
        payload
    );
}

/// Replay a finite export with no ring, turn or kana reads. The same counters
/// must also suffice after losing three complete sectors or half the frames.
#[test]
fn default_loop_recovers_from_persistent_occlusion_and_periodic_sampling() {
    let mut rng = Xorshift32::new(0x1234_5678);
    let payload: Vec<u8> = (0..12_182).map(|_| rng.next_byte()).collect();
    let encoder = StreamEncoder::new(&payload, 2).unwrap();
    let frames = encoder.recommended_loop_frames();
    assert_eq!(frames, 208);
    let mut single = Lane::FIELDS.map(|_| StreamAssembler::new(AssemblerLimits::default()));
    let mut odd = StreamAssembler::new(AssemblerLimits::default());
    let mut obscured = StreamAssembler::new(AssemblerLimits::default());
    let mut first_completion = None;
    for frame in 0..frames as u16 {
        // Feed real RS codewords. Duplicate every capture and drop a burst
        // of 16 frames on each of the four one-sector paths.
        let words = encoder.words(frame);
        for (sector, lane) in Lane::FIELDS.into_iter().enumerate() {
            let data = decode_lane(lane, words.lane(lane), &[]).unwrap();
            let packet = parse_atom_lane(lane, &data).unwrap();
            if !(40..56).contains(&frame) {
                single[sector].push_atoms(&packet);
                single[sector].push_atoms(&packet);
            }
            if frame % 2 == 1 {
                odd.push_atoms(&packet);
            }
            if sector != 3 {
                obscured.push_atoms(&packet);
            }
        }
        let dots = decode_lane(Lane::D, &words.d, &[]).unwrap();
        obscured.push_d_lane(&parse_d_lane(&dots).unwrap());
        if obscured.progress().complete {
            first_completion.get_or_insert(frame + 1);
        }
    }
    assert!(
        matches!(first_completion, Some(47..=56)),
        "{first_completion:?}"
    );
    for mut receiver in single.into_iter().chain([odd, obscured]) {
        assert_eq!(receiver.progress().rank, 762);
        assert_eq!(receiver.progress().integrity_failures, 0);
        assert_eq!(
            receiver.take_completed().expect("one pass").payload,
            payload
        );
        assert_eq!(receiver.take_completed(), None);
    }
}

/// A slow receiver that misses every opening card still gets a fresh full loop.
/// Keep only one sector, with an additional burst lost inside the slower pass.
#[test]
fn recovery_pass_alone_survives_a_missing_opening_and_a_burst() {
    let mut rng = Xorshift32::new(0x1234_5678);
    let payload: Vec<_> = (0..12_182).map(|_| rng.next_byte()).collect();
    let encoder = StreamEncoder::new(&payload, 2).unwrap();
    let opening = encoder.playback().opening_frames() as u16;
    let mut single = Lane::FIELDS.map(|_| StreamAssembler::new(AssemblerLimits::default()));
    for index in 0..encoder.recommended_loop_frames() as u16 {
        if (40..56).contains(&index) {
            continue;
        }
        let words = encoder.words(opening + index);
        for (receiver, lane) in single.iter_mut().zip(Lane::FIELDS) {
            let data = decode_lane(lane, words.lane(lane), &[]).unwrap();
            let packet = parse_atom_lane(lane, &data).unwrap();
            receiver.push_atoms(&packet);
            receiver.push_atoms(&packet);
        }
    }
    for mut receiver in single {
        assert_eq!(receiver.progress().integrity_failures, 0);
        assert_eq!(receiver.take_completed().unwrap().payload, payload);
    }
}
