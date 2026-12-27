Attach a stable wire identifier to a struct or enum.

The macro generates an inherent associated constant `WIRE_ID: &str`.
Register the instruction separately by passing this constant to
`InstructionRegistry::register_with_id`.

```rust
use iroha_data_model_derive::instruction;

#[instruction(id = "example.transfer")]
struct Transfer<T>(T)
where
    T: Copy;

#[instruction(id = "example.operation")]
enum Operation {
    Mint,
}

assert_eq!(Transfer::<u8>::WIRE_ID, "example.transfer");
assert_eq!(Operation::WIRE_ID, "example.operation");
```

Applying the attribute to any other item is a compile error.

```compile_fail
use iroha_data_model_derive::instruction;

#[instruction(id = "example.function")]
fn misplaced() {}
```
