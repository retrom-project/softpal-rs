//! Checked subset of Game.exe's named ANI interpreter. See reverse/abi/pal32.json.
use super::*;

#[derive(Clone, Copy, Debug)]
enum Op {
    Marker,
    Commit,
    Wait(u32),
    Move([i32; 3], u32, u8),
    Rotate([i32; 3], u32),
    Scale(i32, u32),
    Alpha(i32, u32),
    Jump(usize),
    End,
}

#[derive(Debug)]
struct Lane {
    op: Op,
    start: u64,
}

#[derive(Debug)]
pub(super) struct NamedAnimation {
    code: BTreeMap<usize, (Op, usize)>,
    pc: usize,
    elapsed: u64,
    due: u64,
    forever: bool,
    ended: bool,
    commit: bool,
    base: [f32; 8],
    settled: [f32; 8],
    lanes: Vec<Lane>,
}

fn word(bytes: &[u8], pc: &mut usize) -> Option<u32> {
    let value = u32::from_le_bytes(bytes.get(*pc..pc.checked_add(4)?)?.try_into().ok()?);
    *pc += 4;
    Some(value)
}

impl NamedAnimation {
    fn parse(bytes: &[u8], sprite: &PalSprite) -> Option<Self> {
        if bytes.len() < 5 || bytes.len() > 4 * 1024 * 1024 {
            return None;
        }
        let mut footer = bytes.len() - 4;
        let entry = word(bytes, &mut footer)? as usize;
        let mut pc = 0;
        let mut code = BTreeMap::new();
        while pc < bytes.len() - 4 && code.len() < 65536 {
            let at = pc;
            let opcode = bytes[pc];
            pc += 1;
            let op = match opcode {
                0xfc | 0xfd => Op::Marker,
                0x13 => Op::Commit,
                0x01 | 0xfe => Op::Wait(word(bytes, &mut pc)?),
                0x00 | 0x0e | 0x0f | 0x12 => {
                    let delta = [
                        word(bytes, &mut pc)? as i32,
                        word(bytes, &mut pc)? as i32,
                        word(bytes, &mut pc)? as i32,
                    ];
                    let duration = word(bytes, &mut pc)?.max(1);
                    let mode = match opcode {
                        0x0e => 1,
                        0x0f => 2,
                        0x12 => 4,
                        _ => 0,
                    };
                    Op::Move(delta, duration, mode)
                }
                0x04 => {
                    let delta = [
                        word(bytes, &mut pc)? as i32,
                        word(bytes, &mut pc)? as i32,
                        word(bytes, &mut pc)? as i32,
                    ];
                    Op::Rotate(delta, word(bytes, &mut pc)?.max(1))
                }
                0x02 | 0x03 => {
                    let delta = word(bytes, &mut pc)? as i32;
                    let duration = word(bytes, &mut pc)?.max(1);
                    if opcode == 2 {
                        Op::Scale(delta, duration)
                    } else {
                        Op::Alpha(delta, duration)
                    }
                }
                0x0a => {
                    let index = word(bytes, &mut pc)? as usize;
                    let mut label = bytes
                        .len()
                        .checked_sub(12usize.checked_add(index.checked_mul(4)?)?)?;
                    Op::Jump(word(bytes, &mut label)? as usize)
                }
                0xff => Op::End,
                _ => return None,
            };
            if pc > bytes.len() - 4 {
                return None;
            }
            code.insert(at, (op, pc));
            if matches!(op, Op::End) {
                break;
            }
        }
        if !code.contains_key(&entry) || !code.values().any(|(op, _)| matches!(op, Op::End)) {
            return None;
        }
        if code
            .values()
            .any(|(op, _)| matches!(op,Op::Jump(target) if !code.contains_key(target)))
        {
            return None;
        }
        Some(Self {
            code,
            pc: entry,
            elapsed: 0,
            due: 0,
            forever: false,
            ended: false,
            commit: false,
            base: [
                sprite.position.x,
                sprite.position.y,
                sprite.position.z,
                sprite.scale,
                f32::from(sprite.color.alpha()),
                sprite.rotation.x,
                sprite.rotation.y,
                sprite.rotation.z,
            ],
            settled: [0.0; 8],
            lanes: Vec::new(),
        })
    }

    fn advance(&mut self, delta_ms: u32) -> [f32; 8] {
        self.elapsed = self.elapsed.saturating_add(u64::from(delta_ms));
        let mut instructions = 0;
        while !self.ended && !self.forever && self.elapsed >= self.due {
            instructions += 1;
            if instructions > 4096 {
                log::warn!("named ANI exceeded its per-frame instruction budget");
                self.ended = true;
                break;
            }
            let Some(&(op, next)) = self.code.get(&self.pc) else {
                self.ended = true;
                break;
            };
            self.pc = next;
            match op {
                Op::Marker => {}
                Op::Commit => self.commit = true,
                Op::Wait(ms) => {
                    if ms == u32::MAX {
                        self.forever = true;
                    } else {
                        self.due = self.due.saturating_add(u64::from(ms));
                    }
                }
                Op::Jump(target) => self.pc = target,
                Op::End => self.ended = true,
                _ => self.lanes.push(Lane {
                    op,
                    start: self.due,
                }),
            }
        }
        let mut value = self.settled;
        self.lanes.retain(|lane| {
            let (duration, amount, mode) = match lane.op {
                Op::Move([x, y, z], ms, mode) => (
                    ms,
                    [x as f32, y as f32, z as f32, 0.0, 0.0, 0.0, 0.0, 0.0],
                    mode,
                ),
                Op::Scale(delta, ms) => (
                    ms,
                    [0.0, 0.0, 0.0, delta as f32 / 100.0, 0.0, 0.0, 0.0, 0.0],
                    0,
                ),
                Op::Alpha(delta, ms) => (ms, [0.0, 0.0, 0.0, 0.0, delta as f32, 0.0, 0.0, 0.0], 0),
                Op::Rotate([x, y, z], ms) => (
                    ms,
                    [0.0, 0.0, 0.0, 0.0, 0.0, x as f32, y as f32, z as f32],
                    0,
                ),
                _ => unreachable!(),
            };
            let elapsed = self.elapsed.saturating_sub(lane.start);
            let done = elapsed >= u64::from(duration) || self.ended;
            let t = if done {
                1.0
            } else {
                elapsed as f32 / duration as f32
            };
            let t = match mode {
                1 => (-(1.0 - t).ln() * 0.55).clamp(0.0, 1.0),
                2 => (1.0 - (-t.ln() * 0.8).min(1.0)).clamp(0.0, 1.0),
                4 => (t * std::f32::consts::FRAC_PI_2).sin(),
                _ => t,
            };
            for i in 0..8 {
                // Native position/alpha interpolation truncates signed deltas.
                let delta = if i == 3 {
                    amount[i] * t
                } else {
                    (amount[i] * t).trunc()
                };
                value[i] += delta;
                if done {
                    self.settled[i] += amount[i];
                }
            }
            !done
        });
        if self.ended && !self.commit {
            return self.base;
        }
        for (component, base) in value.iter_mut().zip(self.base) {
            *component += base;
        }
        value
    }
}

impl SpriteSystem {
    pub fn play_named_animation(&mut self, handle: SpriteHandle, bytes: &[u8]) -> bool {
        let Some(sprite) = self.get(handle) else {
            return false;
        };
        let Some(animation) = NamedAnimation::parse(bytes, sprite) else {
            return false;
        };
        self.stop_motion(handle);
        self.named_animations.insert(handle, animation);
        self.advance_named_animations(0);
        true
    }

    pub(super) fn advance_named_animations(&mut self, delta_ms: u32) {
        let handles: Vec<_> = self.named_animations.keys().copied().collect();
        for handle in handles {
            let Some(mut animation) = self.named_animations.remove(&handle) else {
                continue;
            };
            let [x, y, z, scale, alpha, rx, ry, rz] = animation.advance(delta_ms);
            if self.get(handle).is_none() {
                continue;
            }
            self.set_pos_float(handle, x, y, z);
            self.set_scale_direct(handle, scale.max(0.01));
            self.set_rotate_ex(handle, rx, ry, rz);
            self.set_alpha_direct(handle, alpha.clamp(0.0, 255.0) as u8);
            if !animation.ended {
                self.named_animations.insert(handle, animation);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn script() -> Vec<u8> {
        // Own fixture: wait, then simultaneous alpha + eased movement, wait, end.
        let mut bytes = vec![0xfc, 0x13, 0xfd, 1];
        bytes.extend(80u32.to_le_bytes());
        bytes.push(3);
        bytes.extend(200i32.to_le_bytes());
        bytes.extend(400u32.to_le_bytes());
        bytes.push(0x12);
        for word in [100i32, 0, 0, 400] {
            bytes.extend(word.to_le_bytes());
        }
        bytes.push(0xfe);
        bytes.extend(400u32.to_le_bytes());
        bytes.push(0xff);
        bytes.extend(0u32.to_le_bytes());
        bytes.extend(0u32.to_le_bytes());
        bytes
    }
    fn sprites() -> (SpriteSystem, SpriteHandle) {
        let mut system = SpriteSystem::new();
        let handle = system
            .create_rgba_sprite(1, 1, vec![255; 4], PalVec3::new(10, 20, 0), 0, "fixture")
            .unwrap();
        system.set_alpha(handle, 0);
        (system, handle)
    }
    #[test]
    fn wait_then_parallel_effects_commit_at_end() {
        let (mut system, handle) = sprites();
        assert!(system.play_named_animation(handle, &script()));
        system.advance_motion_entries(80);
        assert_eq!(system.get(handle).unwrap().color.alpha(), 0);
        system.advance_motion_entries(200);
        let sprite = system.get(handle).unwrap();
        assert_eq!(sprite.color.alpha(), 100);
        assert!((sprite.position.x - 80.0).abs() < 1.01);
        system.advance_motion_entries(200);
        assert_eq!(system.get(handle).unwrap().color.alpha(), 200);
        assert_eq!(system.get(handle).unwrap().position.x, 110.0);
        assert_eq!(system.motion_entry_count(), 0);
    }
    #[test]
    fn truncated_and_unknown_programs_do_not_modify_the_sprite() {
        let (mut system, handle) = sprites();
        let mut bytes = script();
        bytes[8] = 0x7e;
        assert!(!system.play_named_animation(handle, &bytes));
        assert!(!system.play_named_animation(handle, &script()[..18]));
        assert_eq!(system.get(handle).unwrap().color.alpha(), 0);
    }
    #[test]
    fn rotation_loops_through_checked_native_label_offsets() {
        let (mut system, handle) = sprites();
        let mut bytes = vec![0xfd, 4];
        for word in [0i32, 0, 512, 1000] {
            bytes.extend(word.to_le_bytes());
        }
        bytes.push(0xfe);
        bytes.extend(1000u32.to_le_bytes());
        bytes.push(0x0a);
        bytes.extend(0u32.to_le_bytes());
        bytes.push(0xff);
        // Label zero points to the rotate instruction; final word is entry PC.
        bytes.extend(1u32.to_le_bytes());
        bytes.extend(1u32.to_le_bytes());
        bytes.extend(0u32.to_le_bytes());
        assert!(system.play_named_animation(handle, &bytes));
        system.advance_motion_entries(500);
        assert_eq!(system.get(handle).unwrap().rotation.z, 256.0);
        system.advance_motion_entries(1000);
        assert_eq!(system.get(handle).unwrap().rotation.z, 768.0);
        assert_eq!(system.motion_entry_count(), 1);
        assert!(system.stop_motion(handle));
    }

    #[test]
    fn stop_and_release_cancel_delayed_effects() {
        let (mut system, handle) = sprites();
        assert!(system.play_named_animation(handle, &script()));
        assert!(system.stop_motion(handle));
        system.advance_motion_entries(500);
        assert_eq!(system.get(handle).unwrap().color.alpha(), 0);
        assert!(system.play_named_animation(handle, &script()));
        system.release(handle);
        assert_eq!(system.motion_entry_count(), 0);
    }
}
