# Safety records of the predecessor release

Written by the encoder of commit `5434cdcc41f42add4abc789d9b3a31c7611605e0`, the release whose records
`predecessor.rs` reads. The tool ran as an example of `iroha_sumeragi` inside a scratch checkout of exactly that commit,
and that release's own decoder read every record back. All keys come from public test labels and belong to no network.

- `fake-*`: the simulator's hash and signatures, keys of `FakeValidators::new(4, 7, None)`.
- `bls-*`: the Iroha hash and BLS-normal signatures, as in production. The seed of each key is
  `TEST ONLY v1 safety record` and one byte from 0 to 3.
- `fake-timeout-36.signature`: seat 0's signature of the timeout at height 5, view 36.

Instance `11…11`, height 1 (`idle-first-*`) or 5, four seats.
Seats 0 to 2 signed every certificate. Prepare and Commit certificates name block `22…22` and result `33…33`.

| File | Bytes | SHA-256 |
|---|---|---|
| `bls-fresh-next.record` | 584 | `696480377b91aed7ee2a1e7456f7fcb33ff96a6c4c844781a546b6fb613bc06a` |
| `bls-idle-first-seat-1.record` | 547 | `a68e3525e5571a96ec9074e57e8bc660494d5124516393a679f1ab54e5d80bd7` |
| `bls-idle-first-seat-2.record` | 547 | `24cb7658ca7795cbdca279d5f69037a4a2e7e7f0df7d6745a4850d368e202e57` |
| `bls-idle-first-seat-3.record` | 547 | `fb79e31e48b2ab66af17c7b3b32df5deb11a769547349e92292b3c105afab39f` |
| `bls-idle-next.record` | 828 | `18bba36cd3889685d149c288d6d5568feb8d07849a84d74fe95de495fcb1bb47` |
| `bls-lock-only.record` | 865 | `eb904a496b3b19f43d8d8b3dbee442e6643dacbcd72dbaf3f298c9e87a572765` |
| `bls-prepare-and-lock.record` | 1041 | `99635b770f2265b596f4e6f705da6085252f5418d2b6cc886e97cdaffbd2d896` |
| `bls-prepare-signed.record` | 760 | `febb7742db4f7d0138abed57212eb0586341df75a5cd3c61fcf7081d2f941153` |
| `bls-prepare-unsigned.record` | 662 | `8e38858ba13ff3fca29d40378ff48b76d4baf6607335fc37dc84590d298564fe` |
| `bls-proposal-signed.record` | 728 | `ac818e7920385ef79d16497f9ba3418862f6c5c3cf2dc1bf2a9c6ed03bbdebd9` |
| `bls-proposal-unsigned.record` | 630 | `4190e3de937dbf90e71fca12d2c7414c82ceb486984f5a349f440a8a8b724f65` |
| `bls-timeout-certificate-with-prepare-qc.record` | 1136 | `fdd2034aa665129a462b80108a52d1717108f958892aabb32597d11f61d97c78` |
| `bls-timeout-with-prepare-qc.record` | 879 | `4ea25057105fde0515fc4f7e1280babbcefa095e5d489a0803ca5f06f1621dcf` |
| `fake-fresh-next.record` | 568 | `86ab686b93db15c00b33e7fcc76adc60c8d9c78c0add6e5e0144a5b09788aab8` |
| `fake-idle-first-late.record` | 531 | `b9c4162fd318923ea70a01a729040569d18c4fe16a7b60611e13be012e449f91` |
| `fake-idle-first-seat-0.record` | 531 | `6cbfd23770d92f14c2aa55b8ec4dac1863cebe00b9e5c69583435fab6cfaa7af` |
| `fake-idle-first-seat-1.record` | 531 | `21c130b534ebaa0ea259f8b26e40678ea6247c48eb8e925783722cbd279f60cd` |
| `fake-idle-first-seat-2.record` | 531 | `3be18b7f62aa44625764f78bd7403c5ba475d08a36e88f13bca93a0e16ec5cc2` |
| `fake-idle-first-seat-3.record` | 531 | `89451ac6081ff7683b06e53db7e9d99f7214992c50a051323ad5fb5c5472bdc8` |
| `fake-idle-first-view-0.record` | 299 | `301fd90c49306ca3b197d69eaf27f66ade2ec37e15d15e71a0024409db3f12aa` |
| `fake-idle-next.record` | 812 | `9e4f06af05b5057e67765924d480045ca5873fc73cbad6d897569ce6d8b741f4` |
| `fake-lock-only.record` | 849 | `be757f33cf7305d59021136bfa4f7f0abab9a05cedf0b803aa110b4ce8bca99f` |
| `fake-prepare-and-lock.record` | 1025 | `58d621c0fd2fccedd534ea7e6c248813c4a156ce36df99af5479863d94c64c64` |
| `fake-prepare-signed.record` | 744 | `7a0dd5574b14a1aa5cc2a2b40a4d17fe06aaf453cba93768d8441960c9cce17e` |
| `fake-prepare-unsigned.record` | 646 | `76ea3383ab25277ae6a0aa339974704056bbf8cc48d421fe66c3e8a33a202e37` |
| `fake-proposal-signed.record` | 712 | `e412e5518087f78ab2e17dd17bdaaabe2d5dc76ceb9ef6d7481acb113fbe805b` |
| `fake-proposal-unsigned.record` | 614 | `00594e2de525dc27f6ce903d5efac6e4f3deec4e5fb39d46f72f201e4a229467` |
| `fake-timeout-certificate-with-prepare-qc.record` | 1120 | `2a72ab67a420826978b8a070e44869a75600ba0cd9bca8497529ed26b733f0da` |
| `fake-timeout-with-prepare-qc.record` | 863 | `da46c833ab1931504f594e094031386d52f08be9a561bf83dde289a838f5b834` |
| `fake-timeout-36.signature` | 96 | `8405849dfa59dcf1ae7695af396839ba99920028d8bb14c13261e1f5e27d3f66` |
