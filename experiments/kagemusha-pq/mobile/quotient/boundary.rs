//! Two table evaluations derived from a split seal and the statement.
//! TODO: authenticate both evaluations over the separately bound halves.
use super::*;
use plonky2::iop::{
    challenger::RecursiveChallenger, ext_target::ExtensionTarget, witness::WitnessWrite,
};
const TAG: &[u8] = b"KP/BOUNDARY/PACK/1";
const WIDTH: usize = 2 * LEN;
const OFFSET: usize = WIDTH - MIDDLE;
const AXES: usize = BITS + 3;
const _: () = assert!(OFFSET == LEN - 3 && AXES == 23);
type X = ExtensionTarget<2>;
#[derive(NoritoSchema, NoritoSerialize, NoritoDeserialize)]
#[norito_schema(name = "iroha::kagemusha_pq::BoundaryClaimV1")]
struct Seal {
    version: u8,
    body: Vec<u8>,
}
fn encode(seal: &[F; 8]) -> Result<Vec<u8>> {
    let mut body = Vec::with_capacity(48);
    put_seal(&mut body, seal)?;
    let _guard = WireLayoutGuard::enter(WireLayout::Compact);
    Ok(to_bytes_bounded(&Seal { version: 1, body }, 112)?)
}
#[derive(Clone, PartialEq, Eq)]
pub(in crate::recursive::whole) struct Boundary {
    seal: [F; 8],
    z: Pair,
    points: [[E; AXES]; 2],
    targets: Pair,
}
impl Boundary {
    fn derive(s: &Statement, bytes: &[u8]) -> Result<Self> {
        ensure!((48..=112).contains(&bytes.len()), "boundary packet");
        let packet: Seal =
            norito::decode_canonical_with_limits(bytes, DecodeLimits::new(48, 112, 112, 8192, 8))?;
        ensure!(
            packet.version == 1 && packet.body.len() == 48,
            "boundary layout"
        );
        let seal = read_seal(&mut packet.body.as_slice())?;
        let mut fs = Fs::new();
        for &c in TAG {
            fs.observe_element(F::from_canonical_u8(c));
        }
        fs.observe_elements(&s.public);
        fs.observe_elements(&s.source);
        fs.observe_extension_elements::<2>(&s.point);
        fs.observe_extension_elements::<2>(&[s.y]);
        fs.observe_elements(&seal);
        let z: Pair = from_fn(|_| fs.get_extension_challenge::<2>());
        ensure!(
            z[0].0[1] != F::ZERO
                && z[1].0[1] != F::ZERO
                && z[0] != z[1]
                && (z[0].0[0] != z[1].0[0] || z[0].0[1] != -z[1].0[1]),
            "boundary points"
        );
        let mut points = [[E::ZERO; AXES]; 2];
        let mut targets = [E::ZERO; 2];
        for (i, t) in z.into_iter().enumerate() {
            let mut power = t;
            let mut g = E::ONE;
            for (j, &r) in s.point.iter().enumerate() {
                g *= r + (E::ONE - r) * power;
                points[i][j] = power;
                power *= power;
            }
            ensure!(g != E::ZERO, "boundary product");
            points[i][BITS] = power;
            let pivot = power * power;
            points[i][BITS + 1] = t * pivot;
            points[i][BITS + 2] = t.exp_u64(OFFSET as u64) * g;
            targets[i] = s.y * pivot;
        }
        Ok(Self {
            seal,
            z,
            points,
            targets,
        })
    }
    pub(super) fn from_context(s: &Statement, seal: &[F; 8]) -> Result<Self> {
        let bytes = encode(seal)?;
        let p = Self::derive(&Statement::parse(&s.context()?)?, &bytes)?;
        ensure!(&p.seal == seal);
        Ok(p)
    }
    pub(super) fn check(&self, v: &Secret, a: &[E], b: &[E]) -> Result<()> {
        let start = Instant::now();
        ensure!(a.len() == MIDDLE && b.len() == MIDDLE && v.encoded.0.len() == LEN);
        // Blocks F, C, shifted A, B. Honest C is zero. Reuse one scratch
        // vector and compute each evaluation by homogeneous folds.
        let mut scratch = Product(vec![E::ZERO; WIDTH]);
        for (r, y) in self.points.iter().zip(self.targets) {
            let mut fold = |block: usize| {
                let row = &mut scratch.0;
                row.fill(E::ZERO);
                match block {
                    0 => {
                        for (dest, &src) in row
                            .iter_mut()
                            .zip(v.pads[..4].iter().chain(&v.encoded.0).chain(&v.pads[4..]))
                        {
                            *dest = E::from(src);
                        }
                    }
                    2 => row[OFFSET..].copy_from_slice(a),
                    3 => row[..MIDDLE].copy_from_slice(b),
                    _ => unreachable!(),
                }
                let mut size = WIDTH;
                for &axis in &r[..BITS + 1] {
                    size /= 2;
                    for j in 0..size {
                        row[j] = row[2 * j] + row[2 * j + 1] * axis;
                    }
                }
                row[0]
            };
            let f = fold(0);
            let low = fold(2);
            let high = fold(3);
            ensure!(
                r[BITS + 2] * f - low - r[BITS + 1] * high == y,
                "boundary table evaluation"
            );
        }
        eprintln!(
            "boundary_checked=local axes={AXES} reads=2 bytes=48 frame={} fold_us={} authentication_pending=true",
            encode(&self.seal)?.len(),
            start.elapsed().as_micros()
        );
        Ok(())
    }
    #[allow(clippy::too_many_arguments)]
    pub(in crate::recursive::whole) fn constrain(
        &self,
        b: &mut B,
        pw: &mut PartialWitness<F>,
        expected: &mut Vec<F>,
        public: &[Target; P],
        source: &[Target; 8],
        point: &[X; BITS],
        y: X,
    ) -> Result<()> {
        let start = b.num_gates();
        let mut fs = RecursiveChallenger::<F, H, 2>::new(b);
        for &byte in TAG {
            fs.observe_element(b.constant(F::from_canonical_u8(byte)));
        }
        fs.observe_elements(public);
        fs.observe_elements(source);
        fs.observe_extension_elements(point);
        fs.observe_extension_element(y);
        for limb in self.seal {
            let id = b.add_virtual_target();
            b.range_check(id, 48);
            pw.set_target(id, limb)?;
            fs.observe_element(id);
            b.register_public_input(id);
            expected.push(limb);
        }
        let z = from_fn(|_| fs.get_extension_challenge(b));
        let mut guard = circuit::denominators(b, z);
        let one = b.one_extension();
        for (i, t) in z.into_iter().enumerate() {
            let mut g = one;
            let mut power = t;
            let mut axes = [one; AXES];
            for (j, &r) in point.iter().enumerate() {
                let comp = b.sub_extension(one, r);
                let factor = b.mul_add_extension(comp, power, r);
                g = b.mul_extension(g, factor);
                axes[j] = power;
                power = b.mul_extension(power, power);
            }
            guard = b.mul_extension(guard, g);
            let square = b.mul_extension(t, t);
            let cube = b.mul_extension(t, square);
            let reciprocal = b.inverse_extension(cube);
            let shift = b.mul_extension(power, reciprocal);
            let pivot = b.mul_extension(power, power);
            axes[BITS] = power;
            axes[BITS + 1] = b.mul_extension(t, pivot);
            axes[BITS + 2] = b.mul_extension(shift, g);
            let target = b.mul_extension(pivot, y);
            for (wire, value) in axes
                .into_iter()
                .zip(self.points[i])
                .chain([(target, self.targets[i])])
            {
                b.register_public_inputs(&wire.0);
                expected.extend(value.0);
            }
        }
        let inv = b.inverse_extension(guard);
        let check = b.mul_extension(guard, inv);
        b.connect_extension(check, one);
        eprintln!(
            "boundary_slot extra_gates={} axes={AXES} reads=2 authentication_pending=true",
            b.num_gates() - start
        );
        Ok(())
    }
}

#[test]
fn only_seal_and_context_determine_two_reads() -> Result<()> {
    let s = Statement {
        public: [F::ZERO; P],
        source: [F::ONE; 8],
        point: [E::ONE; BITS],
        y: E::ONE,
    };
    let mut key = [F::ONE; 8];
    let bytes = encode(&key)?;
    let p = Boundary::from_context(&s, &key)?;
    ensure!(Boundary::derive(&s, &bytes)? == p);
    for i in 0..bytes.len() {
        ensure!(Boundary::derive(&s, &bytes[..i]).is_err());
    }
    let mut extended = bytes.clone();
    extended.push(0);
    ensure!(Boundary::derive(&s, &extended).is_err());
    key[2] += F::ONE;
    ensure!(Boundary::from_context(&s, &key)?.z != p.z);
    key[2] = F::from_canonical_u64(1 << 48);
    ensure!(encode(&key).is_err());
    Ok(())
}
