"""Generate Montgomery-form BN256 scalar lookup entries as little-endian bytes."""

verbose = False

modulus = 0x30644E72E131A029B85045B68181585D2833E84879B9709143E1F593F0000001
montgomery_radix = 2**256 % modulus
table_size = 1 << 16

with open("src/bn256/fr/table_le.bin", "wb") as table:
    for index in range(table_size):
        value = (index * montgomery_radix) % modulus
        if verbose:
            print(index, value)
        table.write(value.to_bytes(32, byteorder="little"))
