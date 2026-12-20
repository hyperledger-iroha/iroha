//! Iroha 3 daemon binary.
fn main() {
    irohad::main_entry(iroha_core::compiled_build_metadata!());
}

#[cfg(all(test, windows, target_env = "msvc"))]
#[test]
fn daemon_image_reserves_the_startup_stack() {
    use std::io::{Read as _, Seek as _, SeekFrom};

    // Read the linked image itself: changing Tokio or the test thread's stack
    // cannot raise the initial thread's PE SizeOfStackReserve.
    let mut image = std::fs::File::open(std::env::current_exe().unwrap()).unwrap();
    image.seek(SeekFrom::Start(0x3c)).unwrap();
    let mut offset = [0; 4];
    image.read_exact(&mut offset).unwrap();
    image
        .seek(SeekFrom::Start(u64::from(u32::from_le_bytes(offset))))
        .unwrap();
    let mut signature = [0; 4];
    image.read_exact(&mut signature).unwrap();
    assert_eq!(&signature, b"PE\0\0");
    // COFF header (20 bytes), then 72 bytes into the PE32 or PE32+ optional header.
    image.seek(SeekFrom::Current(20 + 72)).unwrap();
    let mut reserve = [0; size_of::<usize>()];
    image.read_exact(&mut reserve).unwrap();
    assert!(
        usize::from_le_bytes(reserve)
            >= iroha_config::parameters::defaults::concurrency::TOKIO_STACK_BYTES_MIN
    );
}
