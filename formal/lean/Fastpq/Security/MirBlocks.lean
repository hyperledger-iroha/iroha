import Fastpq.Security.MirTranslation

/-! Normal control registers from rustc. Regenerate via fastpq_mir_blocks.render
after reviewing the full instruction pins in fastpq_verifier_mir.py. -/

-- Rust: crates/fastpq_prover/src/backend/deep_engine.rs::fn verify_bound(
-- Rust: crates/fastpq_prover/src/backend/deep_proof.rs::impl DecodedProof {
-- Rust: crates/norito/src/lib.rs::fn decode_canonical_with_limits<

namespace Fastpq.Security.MirTranslation.Blocks

def frameCode : Code
  | 0 => .jump 1
  | 1 => .call .enter 0 2
  | 2 => .ret
  | _ => .invalid

def committedCode : Code
  | 0 => .call .callbackBody 4 1
  | 1 => .relay 4 11 2
  | 2 => .relay 11 10 3
  | 3 => .relay 10 9 4
  | 4 => .jump 5
  | 5 => .relay 4 0 256
  | 256 => .ret
  | _ => .invalid

def bodyCode : Code
  | 0 => .call .policy 3 1
  | 1 => .relay 3 2 2
  | 2 => .switch 2 4 5
  | 3 => .invalid
  | 4 => .call .decoder 10 6
  | 5 => .write false 11
  | 6 => .relay 10 9 7
  | 7 => .switch 9 8 9
  | 8 => .call .decoded 0 10
  | 9 => .write false 11
  | 10 => .jump 11
  | 11 => .ret
  | _ => .invalid

def decodeCode : Code
  | 0 => .jump 1
  | 1 => .call .size 5 2
  | 2 => .relay 5 4 3
  | 3 => .switch 4 5 6
  | 4 => .invalid
  | 5 => .jump 7
  | 6 => .write false 29
  | 7 => .call .canonical 12 8
  | 8 => .relay 12 11 9
  | 9 => .switch 11 10 11
  | 10 => .call .count 19 12
  | 11 => .write false 28
  | 12 => .switch 19 15 13
  | 13 => .jump 14
  | 14 => .write false 27
  | 15 => .jump 16
  | 16 => .jump 17
  | 17 => .jump 18
  | 18 => .jump 19
  | 19 => .jump 20
  | 20 => .call .shape 28 21
  | 21 => .relay 28 27 22
  | 22 => .switch 27 23 24
  | 23 => .write true 26
  | 24 => .write false 25
  | 25 => .jump 27
  | 26 => .jump 29
  | 27 => .jump 28
  | 28 => .jump 29
  | 29 => .ret
  | _ => .invalid

def decodedCode : Code
  | 0 => .call .binding 7 1
  | 1 => .relay 7 6 2
  | 2 => .relay 6 5 3
  | 3 => .switch 5 5 6
  | 4 => .invalid
  | 5 => .call .bound 0 7
  | 6 => .write false 8
  | 7 => .jump 8
  | 8 => .ret
  | _ => .invalid

def boundCode : Code
  | 0 => .jump 1
  | 1 => .jump 2
  | 2 => .jump 3
  | 3 => .call .first 13 4
  | 4 => .relay 13 12 5
  | 5 => .relay 12 11 6
  | 6 => .switch 11 8 9
  | 7 => .invalid
  | 8 => .call .dummy 8 10
  | 9 => .write false 144
  | 10 => .switch 8 14 11
  | 11 => .jump 12
  | 12 => .jump 13
  | 13 => .write false 130
  | 14 => .jump 15
  | 15 => .jump 16
  | 16 => .call .row 22 17
  | 17 => .relay 22 21 18
  | 18 => .relay 21 20 19
  | 19 => .switch 20 20 21
  | 20 => .call .alpha 31 22
  | 21 => .write false 145
  | 22 => .relay 31 30 23
  | 23 => .switch 30 24 25
  | 24 => .jump 26
  | 25 => .write false 146
  | 26 => .call .quotient 38 27
  | 27 => .relay 38 37 28
  | 28 => .relay 37 36 29
  | 29 => .switch 36 30 31
  | 30 => .call .z 50 32
  | 31 => .write false 147
  | 32 => .relay 50 49 33
  | 33 => .switch 49 34 35
  | 34 => .jump 36
  | 35 => .write false 148
  | 36 => .jump 37
  | 37 => .jump 38
  | 38 => .jump 39
  | 39 => .jump 40
  | 40 => .call .answers 57 41
  | 41 => .relay 57 56 42
  | 42 => .relay 56 55 43
  | 43 => .switch 55 44 45
  | 44 => .call .lambda 72 46
  | 45 => .write false 149
  | 46 => .relay 72 71 47
  | 47 => .switch 71 48 49
  | 48 => .jump 50
  | 49 => .write false 150
  | 50 => .jump 51
  | 51 => .jump 52
  | 52 => .jump 53
  | 53 => .jump 54
  | 54 => .jump 55
  | 55 => .next 85 56
  | 56 => .switch 85 58 57
  | 57 => .jump 59
  | 58 => .jump 72
  | 59 => .jump 60
  | 60 => .jump 61
  | 61 => .call .root 92 62
  | 62 => .relay 92 91 63
  | 63 => .relay 91 90 64
  | 64 => .switch 90 65 66
  | 65 => .call .beta 107 67
  | 66 => .write false 151
  | 67 => .relay 107 106 68
  | 68 => .switch 106 69 70
  | 69 => .jump 71
  | 70 => .write false 152
  | 71 => .jump 55
  | 72 => .jump 73
  | 73 => .call .last 114 74
  | 74 => .relay 114 113 75
  | 75 => .relay 113 112 76
  | 76 => .switch 112 77 78
  | 77 => .call .challenge 128 80
  | 78 => .write false 153
  | 79 => .write false 129
  | 80 => .relay 128 127 81
  | 81 => .relay 127 126 82
  | 82 => .switch 126 83 84
  | 83 => .compare .queries 86 85
  | 84 => .write false 154
  | 85 => .compare .queries 87 142
  | 86 => .compare .queries 88 143
  | 87 => .jump 79
  | 88 => .jump 89
  | 89 => .call .plans 135 90
  | 90 => .relay 135 134 91
  | 91 => .switch 134 92 93
  | 92 => .call .geometry 143 94
  | 93 => .write false 155
  | 94 => .relay 143 142 95
  | 95 => .switch 142 96 97
  | 96 => .jump 98
  | 97 => .write false 156
  | 98 => .jump 99
  | 99 => .jump 100
  | 100 => .jump 101
  | 101 => .jump 102
  | 102 => .call .ood 149 103
  | 103 => .relay 149 148 104
  | 104 => .switch 148 105 106
  | 105 => .call .authenticate 166 107
  | 106 => .write false 157
  | 107 => .relay 166 165 108
  | 108 => .switch 165 109 110
  | 109 => .jump 111
  | 110 => .write false 158
  | 111 => .call .chains 174 112
  | 112 => .relay 174 173 113
  | 113 => .switch 173 114 115
  | 114 => .jump 116
  | 115 => .write false 159
  | 116 => .jump 117
  | 117 => .jump 118
  | 118 => .jump 119
  | 119 => .jump 120
  | 120 => .jump 121
  | 121 => .write true 122
  | 122 => .jump 123
  | 123 => .jump 124
  | 124 => .jump 125
  | 125 => .jump 131
  | 126 => .jump 127
  | 127 => .jump 128
  | 128 => .jump 129
  | 129 => .jump 130
  | 130 => .jump 131
  | 131 => .ret
  | 142 => .jump 87
  | 143 => .jump 88
  | 144 => .jump 130
  | 145 => .jump 130
  | 146 => .jump 130
  | 147 => .jump 129
  | 148 => .jump 129
  | 149 => .jump 129
  | 150 => .jump 129
  | 151 => .jump 129
  | 152 => .jump 129
  | 153 => .jump 129
  | 154 => .jump 129
  | 155 => .jump 128
  | 156 => .jump 128
  | 157 => .jump 127
  | 158 => .jump 126
  | 159 => .jump 126
  | _ => .invalid

def canonicalCode : Code
  | 0 => .jump 1
  | 1 => .call .slot 5 2
  | 2 => .relay 5 4 3
  | 3 => .switch 4 5 6
  | 4 => .invalid
  | 5 => .call .value 0 8
  | 6 => .write false 7
  | 7 => .jump 9
  | 8 => .jump 10
  | 9 => .jump 10
  | 10 => .ret
  | _ => .invalid

def slotCode : Code
  | 0 => .call .header 5 1
  | 1 => .relay 5 4 2
  | 2 => .switch 4 4 5
  | 3 => .invalid
  | 4 => .jump 6
  | 5 => .write false 8
  | 6 => .jump 7
  | 7 => .call .outer 0 8
  | 8 => .ret
  | _ => .invalid

def scopeCode : Code
  | 0 => .call .inner 0 1
  | 1 => .ret
  | _ => .invalid

def scopedCode : Code
  | 0 => .jump 1
  | 1 => .jump 2
  | 2 => .call .payload 5 3
  | 3 => .switch 5 9 5
  | 4 => .invalid
  | 5 => .compare .badCompression 7 256
  | 6 => .write false 26
  | 7 => .jump 10
  | 8 => .write false 26
  | 9 => .call .populated 21 12
  | 10 => .compare .badTag 6 11
  | 11 => .write false 26
  | 12 => .relay 21 20 13
  | 13 => .switch 20 14 15
  | 14 => .call .reencode 0 16
  | 15 => .write false 30
  | 16 => .jump 17
  | 17 => .jump 20
  | 18 => .jump 19
  | 19 => .jump 20
  | 20 => .ret
  | 24 => .compare .dropped 18 25
  | 25 => .jump 18
  | 26 => .switch 5 18 24
  | 30 => .jump 26
  | 256 => .compare .badEncoding 8 6
  | _ => .invalid

def fieldCode : Code
  | 0 => .call .plain 3 1
  | 1 => .relay 3 2 2
  | 2 => .switch 2 4 5
  | 3 => .invalid
  | 4 => .jump 6
  | 5 => .write false 9
  | 6 => .jump 7
  | 7 => .call .typed 0 8
  | 8 => .jump 9
  | 9 => .ret
  | _ => .invalid

def headerCode : Code
  | 0 => .call .read 4 1
  | 1 => .relay 4 3 2
  | 2 => .switch 3 4 5
  | 3 => .invalid
  | 4 => .call .compression 8 6
  | 5 => .write false 14
  | 6 => .switch 8 7 11
  | 7 => .call .flags 13 8
  | 8 => .relay 13 11 9
  | 9 => .switch 11 12 10
  | 10 => .jump 11
  | 11 => .write false 14
  | 12 => .jump 13
  | 13 => .write true 14
  | 14 => .ret
  | _ => .invalid

def payloadCode : Code
  | 0 => .jump 1
  | 1 => .call .plain 0 2
  | 2 => .ret
  | _ => .invalid

def plainCode : Code
  | 0 => .call .compression 5 1
  | 1 => .relay 5 4 2
  | 2 => .switch 4 4 5
  | 3 => .invalid
  | 4 => .call .schema 9 6
  | 5 => .write false 12
  | 6 => .relay 9 8 7
  | 7 => .switch 8 8 9
  | 8 => .jump 10
  | 9 => .write false 12
  | 10 => .jump 11
  | 11 => .call .archive 0 12
  | 12 => .ret
  | _ => .invalid

def archiveCode : Code
  | 0 => .jump 1
  | 1 => .call .verified 6 2
  | 2 => .relay 6 5 3
  | 3 => .switch 5 5 6
  | 4 => .invalid
  | 5 => .compare .standard 8 7
  | 6 => .write false 15
  | 7 => .compare .explicitLimit 14 13
  | 8 => .jump 9
  | 9 => .call .archiveLimit 13 10
  | 10 => .relay 13 12 11
  | 11 => .switch 12 14 12
  | 12 => .write false 15
  | 13 => .write false 15
  | 14 => .write true 15
  | 15 => .ret
  | _ => .invalid

def checksumCode : Code
  | 0 => .call .slice 6 1
  | 1 => .relay 6 5 2
  | 2 => .relay 5 4 3
  | 3 => .switch 4 5 6
  | 4 => .invalid
  | 5 => .call .length 15 7
  | 6 => .write false 18
  | 7 => .relay 15 14 8
  | 8 => .switch 14 9 10
  | 9 => .call .padding 13 11
  | 10 => .write false 18
  | 11 => .relay 13 12 12
  | 12 => .switch 12 13 14
  | 13 => .call .crc 24 15
  | 14 => .write false 18
  | 15 => .switch 24 17 16
  | 16 => .write false 18
  | 17 => .write true 18
  | 18 => .ret
  | _ => .invalid

def reencodeCode : Code
  | 0 => .jump 1
  | 1 => .call .finish 0 2
  | 2 => .ret
  | _ => .invalid

end Fastpq.Security.MirTranslation.Blocks
