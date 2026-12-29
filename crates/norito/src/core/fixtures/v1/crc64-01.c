
        const POLY_REV: u64 = 0xC96C_5795_D787_0F42;

        #[no_mangle]
        pub unsafe extern "C" fn norito_crc64_gpu(
            data: *const u8,
            len: usize,
            out: *mut u64,
        ) -> i32 {
            if data.is_null() || out.is_null() {
                return -1;
            }
            let bytes = std::slice::from_raw_parts(data, len);
            let mut crc = !0u64;
            for &b in bytes {
                crc ^= b as u64;
                for _ in 0..8 {
                    if (crc & 1) != 0 {
                        crc = (crc >> 1) ^ POLY_REV;
                    } else {
                        crc >>= 1;
                    }
                }
            }
            unsafe { *out = !crc };
            0
        }
