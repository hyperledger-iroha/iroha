//! Benchmarks for decoding instructions via different registries.
//!
//! This Criterion benchmark compares decoding performance between a simple
//! vector-backed registry and the production `InstructionRegistry`.
use criterion::{Criterion, Throughput};
use iroha_data_model::{
    Level,
    isi::{
        Instruction, InstructionBox, InstructionConstructor, InstructionRegistry, Log, registry,
    },
    prelude::Decode,
};
use norito::core;
use std::hint::black_box;
/// Minimal vector-backed registry used for benchmarking decode performance.
struct VecRegistry {
    entries: Vec<(&'static str, InstructionConstructor)>,
}
impl VecRegistry {
    /// Create an empty vector-backed registry.
    fn new() -> Self {
        Self {
            entries: Vec::new(),
        }
    }
    /// Register a single instruction type in the registry.
    fn register<T>(mut self) -> Self
    where
        T: Instruction + Decode + 'static,
    {
        fn ctor<T>(flags: u8, input: &[u8]) -> Result<InstructionBox, norito::Error>
        where
            T: Instruction + Decode + 'static,
        {
            let _flags = core::DecodeFlagsGuard::enter(flags);
            let instruction = T::decode(&mut &*input)?;
            Ok(Box::new(instruction).into_instruction_box())
        }
        let name = std::any::type_name::<T>();
        self.entries.push((name, ctor::<T>));
        self
    }
    /// Decode an instruction by its type name using the stored constructor.
    fn decode(
        &self,
        name: &str,
        flags: u8,
        bytes: &[u8],
    ) -> Option<Result<InstructionBox, norito::Error>> {
        self.entries
            .iter()
            .find(|(n, _)| *n == name)
            .map(|(_, ctor)| ctor(flags, bytes))
    }
}
/// Benchmark the decode path for a vector registry vs. `InstructionRegistry`.
fn bench_decode(c: &mut Criterion) {
    let name = std::any::type_name::<Log>();
    let instruction = Log::new(Level::INFO, "bench".into());
    let framed_bytes =
        norito::to_bytes(&instruction).expect("serialize instruction with Norito header");
    let view = core::from_bytes_view(&framed_bytes).expect("validate framed bytes");
    let flags = view.flags();
    let payload = view.as_bytes().to_vec();
    let vec_registry = VecRegistry::new().register::<Log>();
    let hash_registry = InstructionRegistry::new().register_with_id::<Log>(Log::WIRE_ID);
    let boxed = InstructionBox::from(instruction);
    let boxed_payload = norito::codec::encode_adaptive(&boxed);
    c.bench_function("decode_vec", |b| {
        b.iter(|| {
            vec_registry.decode(name, flags, &payload).unwrap().unwrap();
        })
    });
    c.bench_function("decode_hashmap", |b| {
        b.iter(|| {
            hash_registry
                .decode(Log::WIRE_ID, &framed_bytes)
                .unwrap()
                .unwrap();
        })
    });
    c.bench_function("decode_instruction_box_pair_owned", |b| {
        b.iter(|| {
            let (wire_id, bytes): (String, Vec<u8>) =
                norito::codec::decode_exact_from_slice(&boxed_payload)
                    .expect("decode owned instruction pair");
            hash_registry.decode(&wire_id, &bytes).unwrap().unwrap();
        })
    });
    c.bench_function("decode_instruction_box", |b| {
        b.iter(|| {
            norito::codec::decode_exact_from_slice::<InstructionBox>(&boxed_payload)
                .expect("decode instruction box");
        })
    });
}

/// Measure release-inventory membership for every real identifier and an equally long miss.
fn bench_membership(c: &mut Criterion) {
    let dynamic = registry::default();
    let mut ids = Vec::new();
    for (index, entry) in registry::built_in_instruction_schemas().enumerate() {
        ids.push(entry.wire_id.to_owned());
        let mut miss = entry.wire_id.to_owned();
        let position = index % miss.len();
        miss.replace_range(position..position + 1, "@");
        ids.push(miss);
    }
    let mut group = c.benchmark_group("instruction_wire_id_membership");
    group.throughput(Throughput::Elements(ids.len() as u64));
    group.bench_function("default_decoder_registry", |b| {
        b.iter(|| {
            for id in &ids {
                black_box(dynamic.contains(black_box(id.as_str())));
            }
        })
    });
    group.bench_function("static_inventory", |b| {
        b.iter(|| {
            for id in &ids {
                black_box(registry::is_instruction_wire_id_registered(black_box(
                    id.as_str(),
                )));
            }
        })
    });
    group.finish();
}

/// Entry point for the benchmark binary.
fn main() {
    let mut c = Criterion::default().configure_from_args();
    bench_decode(&mut c);
    bench_membership(&mut c);
    c.final_summary();
}
