include!("shared_note_hash_trace.rs");
macro_rules! define_note_air_trace_core_v1 {
    (
        error: $error:ident,
        role: $role:ident,
        fixed_row: $fixed_row:ident,
        base_width: $base_width:ident,
        copy_width: $copy_width:ident,
        sha_bits_per_group: $sha_bits_per_group:ident,
        tree_depth: $tree_depth:ident $(,)?
    ) => {
        define_note_air_hash_trace_v1! {
            error: $error, role: $role, fixed_row: $fixed_row, base_width: $base_width,
            copy_width: $copy_width, sha_bits_per_group: $sha_bits_per_group,
        }
        impl TraceBuilderV1<'_> {
            fn check_assignments(&self) -> bool {
                self.witness.is_some()
            }
            fn check_invocation(
                &mut self,
                role: $role,
                message: &[u8],
                digest: [u8; 32],
            ) -> Result<(), $error> {
                if self.witness.is_none() {
                    return Ok(());
                }
                let expected = self
                    .invocation_oracle
                    .get(self.invocation_cursor)
                    .ok_or($error::Topology)?;
                if expected.role != role
                    || expected.preimage != message
                    || expected.digest != digest
                {
                    return Err($error::Assignment);
                }
                self.invocation_cursor += 1;
                Ok(())
            }
            fn push_node_select(
                &mut self,
                input: u8,
                level: u8,
                position_bit: ByteVariableV1,
                current: [ByteVariableV1; 32],
                sibling: [ByteVariableV1; 32],
            ) -> Result<([ByteVariableV1; 32], [ByteVariableV1; 32]), $error> {
                let bit = self.assignment[position_bit.0];
                if self.witness.is_some() && bit > 1 {
                    return Err($error::Assignment);
                }
                let left_bytes = core::array::from_fn(|index| {
                    if bit == 0 {
                        self.assignment[current[index].0]
                    } else {
                        self.assignment[sibling[index].0]
                    }
                });
                let right_bytes = core::array::from_fn(|index| {
                    if bit == 0 {
                        self.assignment[sibling[index].0]
                    } else {
                        self.assignment[current[index].0]
                    }
                });
                let left = self.allocate_bytes(left_bytes);
                let right = self.allocate_bytes(right_bytes);
                for byte in 0..32 {
                    let cells = [
                        CopyCellV1::Variable(current[byte]),
                        CopyCellV1::Variable(sibling[byte]),
                        CopyCellV1::Variable(left[byte]),
                        CopyCellV1::Variable(right[byte]),
                        CopyCellV1::Variable(position_bit),
                        CopyCellV1::Inactive,
                        CopyCellV1::Inactive,
                        CopyCellV1::Inactive,
                    ];
                    self.push_row(
                        $fixed_row::NodeSelect {
                            input,
                            level,
                            byte: u8::try_from(byte).map_err(|_| $error::Resource)?,
                        },
                        cells,
                        Self::empty_row(),
                    )?;
                }
                Ok((left, right))
            }
            fn push_nonzero(
                &mut self,
                component: u16,
                variables: &[ByteVariableV1],
            ) -> Result<(), $error> {
                if variables.is_empty() || variables.len() > 32 {
                    return Err($error::Topology);
                }
                let chunks = variables.len().div_ceil($copy_width);
                let selected = variables
                    .iter()
                    .position(|variable| self.assignment[variable.0] != 0);
                if self.witness.is_some() && selected.is_none() {
                    return Err($error::Assignment);
                }
                let mut running = 0_u8;
                for chunk in 0..chunks {
                    let start = chunk * $copy_width;
                    let end = (start + $copy_width).min(variables.len());
                    let mut cells = [CopyCellV1::Inactive; $copy_width];
                    for (cell, variable) in cells.iter_mut().zip(&variables[start..end]) {
                        *cell = CopyCellV1::Variable(*variable);
                    }
                    let mut row = Self::empty_row();
                    row[SCRATCH_RUNNING_BEFORE] = F(u64::from(running));
                    if let Some(selected) = selected
                        && (start..end).contains(&selected)
                    {
                        let within = selected - start;
                        row[SCRATCH_NONZERO_BYTE_SELECT_OFFSET + within] = F::ONE;
                        let byte = self.assignment[variables[selected].0];
                        let selected_bit = byte.trailing_zeros() as usize;
                        row[SCRATCH_NONZERO_BIT_SELECT_OFFSET + selected_bit] = F::ONE;
                        for bit in 0..8 {
                            row[SCRATCH_BYTE_BITS_OFFSET + bit] = F(u64::from((byte >> bit) & 1));
                        }
                        running = 1;
                    }
                    row[SCRATCH_RUNNING_AFTER] = F(u64::from(running));
                    self.push_row(
                        $fixed_row::NonZero {
                            component,
                            chunk: u8::try_from(chunk).map_err(|_| $error::Resource)?,
                            chunks: u8::try_from(chunks).map_err(|_| $error::Resource)?,
                        },
                        cells,
                        row,
                    )?;
                }
                Ok(())
            }
            fn push_sum(
                &mut self,
                side: SumSideV1,
                operands: &[[ByteVariableV1; 16]],
                sum: u128,
            ) -> Result<[ByteVariableV1; 16], $error> {
                if operands.is_empty() || operands.len() > 2 {
                    return Err($error::Topology);
                }
                let sum_variables = self.allocate_bytes(sum.to_be_bytes());
                let mut carry = 0_u16;
                for little_byte in 0..16 {
                    let byte = 15 - little_byte;
                    let wide = operands.iter().fold(u16::from(carry), |value, operand| {
                        value + u16::from(self.assignment[operand[byte].0])
                    });
                    let output = self.assignment[sum_variables[byte].0];
                    if self.witness.is_some() && u16::from(output) != (wide & 0xff) {
                        return Err($error::Assignment);
                    }
                    let next_carry = wide >> 8;
                    let mut cells = [CopyCellV1::Inactive; $copy_width];
                    for (cell, operand) in cells.iter_mut().zip(operands) {
                        *cell = CopyCellV1::Variable(operand[byte]);
                    }
                    cells[2] = CopyCellV1::Variable(sum_variables[byte]);
                    let mut row = Self::empty_row();
                    row[SCRATCH_RELATION_CARRY_BEFORE] = F(u64::from(carry));
                    row[SCRATCH_RELATION_CARRY_AFTER] = F(u64::from(next_carry));
                    for bit in 0..8 {
                        row[SCRATCH_BYTE_BITS_OFFSET + bit] = F(u64::from((output >> bit) & 1));
                    }
                    for bit in 0..2 {
                        row[SCRATCH_RELATION_CARRY_BITS_OFFSET + bit] =
                            F(u64::from((next_carry >> bit) & 1));
                    }
                    self.push_row(
                        $fixed_row::Sum {
                            side,
                            byte: u8::try_from(little_byte).map_err(|_| $error::Resource)?,
                        },
                        cells,
                        row,
                    )?;
                    carry = next_carry;
                }
                if self.witness.is_some() && carry != 0 {
                    return Err($error::Assignment);
                }
                Ok(sum_variables)
            }
        }
        fn signed_small_field(value: i16) -> F {
            if value >= 0 {
                F(u64::from(value.unsigned_abs()))
            } else {
                F::ZERO.sub(F(u64::from(value.unsigned_abs())))
            }
        }
        fn dummy_path() -> [[u8; 32]; $tree_depth] {
            [[0; 32]; $tree_depth]
        }
    };
}
