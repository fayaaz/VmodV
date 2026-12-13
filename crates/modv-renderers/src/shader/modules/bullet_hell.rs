//! Bullet Hell — a standalone vertical-shmup music visual.
//!
//! A neon danmaku cabinet that plays as a continuous game: a player
//! interceptor weaves along the bottom while drones warp in at the top,
//! stream down the field weaving toward it, shoot back, take hits, explode
//! and are replaced in a new lane and skin — the survivors fly clean past
//! the interceptor and out of the bottom. A boss eye periodically enters,
//! hovers and drains health under fire, dies in a double blast, and its
//! skull escorts dive past the player before the next encounter warps in.
//! Five bullet families pour out of the live drones in spirals, ring bursts,
//! aimed fans, falling curtains and sweeping lasers. Everything is drawn
//! procedurally from signed distance fields and a tiny embedded pixel-art
//! atlas (16×16, two bits per pixel) — the characters are real sprites,
//! sampled with nearest-neighbour pixels and sheared to bank, not smooth
//! vector blobs. The whole lifecycle is a pure function of time (each
//! flyer's descent, death and replacement are derived analytically from
//! its cycle), so the game never needs CPU-side state.
//!
//! # Art
//!
//! The characters are a hand-authored 16×16 pixel-art cast (interceptor,
//! moth, manta, spider, jellyfish, skull drones, boss eye, option pods),
//! shaded with the pixelfx contract: hard ramp steps, white rims and cores,
//! saturated middles and light carried outside the silhouette. Nine bullet
//! shapes (orb, diamond, needle, ring, petal, star, hex, crescent, eye) spin
//! and mix across the emitters. The background streams past like a real
//! forward flight: a world-locked scrolling grid and runway rails move at
//! exactly the flyers' descent speed, three parallax star layers outrun it
//! or lag behind it by depth, and the fbm nebula, galaxy band, turning
//! mandala and ringed planet all drift downward through the field.
//!
//! # Music reactivity
//!
//! The module requests `["bass", "mid", "treble"]`, so it reacts with no user
//! setup:
//!
//! * **bass** grows the ring-burst radius and the boss aura, lengthens the
//!   thruster flame and adds a little screen shake (the boss health bar
//!   instead tracks the encounter: it drains as the boss takes hits, sits
//!   empty while the wreckage clears, and refills on re-entry);
//! * **mid** speeds the spiral's rotation and swings the drones' weave;
//! * **treble** brightens the starfield and lasers and lights the power meter;
//! * **kick** (`u.u_kick`) punches the explosion cycle, the muzzle flash, the
//!   shake and a warm screen flash.
//!
//! `Audio Response` scales every contribution, so a silent scene still plays
//! as a game in motion.
//!
//! # Props
//!
//! `Speed` drives the whole clock, `Bullet Density` thins every emitter's
//! stream, `Glow` scales the neon, `Hue Shift` rotates the final palette,
//! `Audio Response` scales the music mapping and `Zoom` reframes the
//! playfield.

#![forbid(unsafe_code)]

use crate::shader::default_shader::direct_fragment;
use crate::shader::modules::{ShaderModule, fragment_with_props};
use crate::shader::uniforms::{PropKind, ShaderProp};

const BODY: &str = r#"
// ===========================================================================
// constants and palette
// ===========================================================================
const PI: f32 = 3.14159265358979;
const TAU: f32 = 6.28318530717959;

const HOT_PINK: vec3<f32> = vec3<f32>(1.00, 0.20, 0.60);
const CYAN: vec3<f32> = vec3<f32>(0.20, 0.95, 1.00);
const GOLD: vec3<f32> = vec3<f32>(1.00, 0.80, 0.25);
const VIOLET: vec3<f32> = vec3<f32>(0.70, 0.40, 1.00);
const CRIMSON: vec3<f32> = vec3<f32>(1.00, 0.15, 0.25);
const MINT: vec3<f32> = vec3<f32>(0.70, 1.00, 0.80);
const EMBER: vec3<f32> = vec3<f32>(1.00, 0.45, 0.12);
const FROST: vec3<f32> = vec3<f32>(0.55, 0.90, 1.00);

// ---------------------------------------------------------------------------
// 16x16 sprite atlas: two bits per pixel (0 transparent, 1 outline, 2 body,
// 3 highlight). One u32 per row; pixel x lives at bits x*2.
//   player   rows  0..15   interceptor, nose up
//   wasp     rows 16..31   moth drone
//   boss     rows 32..47   eye core
//   pod      rows 48..63   orbiting option pod
// ---------------------------------------------------------------------------

const SPRITE_ATLAS: array<u32, 1024> = array<u32, 1024>(
  0x00000000u, 0x00000000u, 0x00000000u, 0x00000000u,
  0x00000000u, 0x00000000u, 0x00000000u, 0x00000000u,
  0x00000000u, 0x10000000u, 0x00000001u, 0x00000000u,
  0x00000000u, 0x81000000u, 0x00000018u, 0x00000000u,
  0x00000000u, 0x8c100000u, 0x000001c8u, 0x00000000u,
  0x00000000u, 0x8c100000u, 0x000001c8u, 0x00000000u,
  0x00000000u, 0x8c100000u, 0x000001c8u, 0x00000000u,
  0x00000000u, 0x8ca10000u, 0x00001ac8u, 0x00000000u,
  0x00000000u, 0x8cc10000u, 0x00001cc8u, 0x00000000u,
  0x00000000u, 0x8cc10000u, 0x00001cc8u, 0x00000000u,
  0x00000000u, 0x8bb10000u, 0x00001bb8u, 0x00000000u,
  0x00000000u, 0x8cba1000u, 0x0001abc8u, 0x00000000u,
  0x00000000u, 0x89ba1000u, 0x0001ab98u, 0x00000000u,
  0x00000000u, 0x8bba1000u, 0x0001abb8u, 0x00000000u,
  0x00000000u, 0x8bbac110u, 0x011cabb8u, 0x00000000u,
  0x00000000u, 0xbbbacc91u, 0x19ccabbbu, 0x00000000u,
  0x11000000u, 0xb9babac9u, 0x9cabab9bu, 0x00000011u,
  0xc9110000u, 0x99babbacu, 0xcabbab99u, 0x0000119cu,
  0xccc91000u, 0x9cbabbbbu, 0xbbbbabc9u, 0x00019cccu,
  0xbacc9100u, 0xcbbabbbbu, 0xbbbbabbcu, 0x0019ccabu,
  0xbbacc910u, 0xcbbabbbbu, 0xbbbbabbcu, 0x019ccabbu,
  0xaaba9910u, 0xcbbabbbbu, 0xbbbbabbcu, 0x0199abaau,
  0xaaaca100u, 0xbbbabbbau, 0xabbbabbbu, 0x001acaaau,
  0xaaaca100u, 0xbbaaaaaau, 0xaaaaaabbu, 0x001acaaau,
  0xaaaca100u, 0xbba19999u, 0x99991abbu, 0x001acaaau,
  0x19aca100u, 0xbba11111u, 0x11111abbu, 0x001aca91u,
  0x01111000u, 0xba991000u, 0x000199abu, 0x00011110u,
  0x00000000u, 0xa9999100u, 0x0019999au, 0x00000000u,
  0x00000000u, 0xa9669910u, 0x0199669au, 0x00000000u,
  0x00000000u, 0xa199bb10u, 0x01bb991au, 0x00000000u,
  0x00000000u, 0x10111b10u, 0x01b11101u, 0x00000000u,
  0x00000000u, 0x00000100u, 0x00100000u, 0x00000000u,
  0x00000000u, 0x00000000u, 0x00000000u, 0x00000000u,
  0x00000000u, 0x00000000u, 0x00000000u, 0x00000000u,
  0x00000000u, 0x00001000u, 0x00010000u, 0x00000000u,
  0x00000000u, 0x00017100u, 0x00171000u, 0x00000000u,
  0x00000000u, 0x00161000u, 0x00016100u, 0x00000000u,
  0x00001000u, 0x01661000u, 0x00016610u, 0x00010000u,
  0x01114100u, 0x16610000u, 0x00001661u, 0x00141110u,
  0x14774100u, 0x46100011u, 0x11000164u, 0x00147741u,
  0x77644100u, 0x64411147u, 0x74111446u, 0x00144677u,
  0x66641000u, 0x68847777u, 0x77774886u, 0x00014666u,
  0x66641000u, 0x88877666u, 0x66677888u, 0x00014666u,
  0x66641000u, 0x85446666u, 0x66664458u, 0x00014666u,
  0x66441000u, 0x85546666u, 0x66664558u, 0x00014466u,
  0x66441000u, 0x86546666u, 0x66664568u, 0x00014466u,
  0x66410000u, 0x86546666u, 0x66664568u, 0x00001466u,
  0x44410000u, 0x66546666u, 0x66664566u, 0x00001444u,
  0x41100000u, 0x66544444u, 0x44444566u, 0x00000114u,
  0x10000000u, 0x66541111u, 0x11114566u, 0x00000001u,
  0x00000000u, 0x65541000u, 0x00014556u, 0x00000000u,
  0x00000000u, 0x65441000u, 0x00014456u, 0x00000000u,
  0x00000000u, 0x65410000u, 0x00001456u, 0x00000000u,
  0x00000000u, 0x65410000u, 0x00001456u, 0x00000000u,
  0x00000000u, 0x54410000u, 0x00001445u, 0x00000000u,
  0x00000000u, 0x44100000u, 0x00000144u, 0x00000000u,
  0x00000000u, 0x61000000u, 0x00000016u, 0x00000000u,
  0x00000000u, 0x61000000u, 0x00000016u, 0x00000000u,
  0x00000000u, 0x64100000u, 0x00000146u, 0x00000000u,
  0x00000000u, 0x64100000u, 0x00000146u, 0x00000000u,
  0x00000000u, 0x64100000u, 0x00000146u, 0x00000000u,
  0x00000000u, 0x11000000u, 0x00000011u, 0x00000000u,
  0x00000000u, 0x00000000u, 0x00000000u, 0x00000000u,
  0x00000000u, 0x00000000u, 0x00000000u, 0x00000000u,
  0x00000000u, 0x11000000u, 0x00000011u, 0x00000000u,
  0x00000000u, 0x75100000u, 0x00000157u, 0x00000000u,
  0x00000000u, 0x75100000u, 0x00000157u, 0x00000000u,
  0x00000000u, 0x75100000u, 0x00000157u, 0x00000000u,
  0x00000000u, 0x75510001u, 0x10001557u, 0x00000000u,
  0x10000000u, 0x21100012u, 0x21000112u, 0x00000001u,
  0x00000000u, 0x71110121u, 0x12101117u, 0x00000000u,
  0x00000000u, 0x89991521u, 0x12519998u, 0x00000000u,
  0x00000000u, 0x55599910u, 0x01999555u, 0x00000000u,
  0x00000000u, 0x55555781u, 0x18755555u, 0x00000000u,
  0x10011000u, 0x51155779u, 0x97755115u, 0x00011001u,
  0x11122100u, 0x99951559u, 0x95515999u, 0x00122111u,
  0x95211000u, 0xeee99159u, 0x95199eeeu, 0x00011259u,
  0x91100000u, 0x8fee9555u, 0x5559eef8u, 0x00000119u,
  0x91000000u, 0x8ffee955u, 0x559eeff8u, 0x00000019u,
  0x87100000u, 0x18fee915u, 0x519eef81u, 0x00000178u,
  0x87100000u, 0x18fee915u, 0x519eef81u, 0x00000178u,
  0x91000000u, 0x8ffee955u, 0x559eeff8u, 0x00000019u,
  0x91000000u, 0xffee9155u, 0x5519eeffu, 0x00000019u,
  0x91000000u, 0xeee99159u, 0x95199eeeu, 0x00000019u,
  0x10000000u, 0x99911559u, 0x95511999u, 0x00000001u,
  0x10000000u, 0x41115779u, 0x97751114u, 0x00000001u,
  0x00000000u, 0x45555781u, 0x18755554u, 0x00000000u,
  0x00000000u, 0x55599910u, 0x01999555u, 0x00000000u,
  0x00000000u, 0x89991100u, 0x00119998u, 0x00000000u,
  0x00000000u, 0x71110000u, 0x00001117u, 0x00000000u,
  0x00000000u, 0x31000000u, 0x00000013u, 0x00000000u,
  0x00000000u, 0x21000000u, 0x00000012u, 0x00000000u,
  0x00000000u, 0x21000000u, 0x00000012u, 0x00000000u,
  0x00000000u, 0x21000000u, 0x00000012u, 0x00000000u,
  0x00000000u, 0x10000000u, 0x00000001u, 0x00000000u,
  0x00000000u, 0x00000000u, 0x00000000u, 0x00000000u,
  0x00000000u, 0x00000000u, 0x00000000u, 0x00000000u,
  0x00000000u, 0x00000000u, 0x00000000u, 0x00000000u,
  0x00000000u, 0x00000000u, 0x00000000u, 0x00000000u,
  0x00000000u, 0x00000000u, 0x00000000u, 0x00000000u,
  0x00000000u, 0x00000000u, 0x00000000u, 0x00000000u,
  0x00000000u, 0x00000000u, 0x00000000u, 0x00000000u,
  0x00000000u, 0x00000000u, 0x00000000u, 0x00000000u,
  0x00000000u, 0x00000000u, 0x00000000u, 0x00000000u,
  0x00000000u, 0x00000000u, 0x00000000u, 0x00000000u,
  0x00000000u, 0x11100000u, 0x00000111u, 0x00000000u,
  0x00000000u, 0x99910000u, 0x00001999u, 0x00000000u,
  0x00000000u, 0xaa991000u, 0x000199aau, 0x00000000u,
  0x00000000u, 0xbba99100u, 0x00199abbu, 0x00000000u,
  0x00000000u, 0xcba99100u, 0x00199abcu, 0x00000000u,
  0x00000000u, 0xcbb99100u, 0x00199bbcu, 0x00000000u,
  0x00000000u, 0xcbb99100u, 0x00199bbcu, 0x00000000u,
  0x00000000u, 0xbbb99910u, 0x01999bbbu, 0x00000000u,
  0x00000000u, 0xbba99100u, 0x00199abbu, 0x00000000u,
  0x00000000u, 0xbba99100u, 0x00199abbu, 0x00000000u,
  0x00000000u, 0xaaa99100u, 0x00199aaau, 0x00000000u,
  0x00000000u, 0xaaa99100u, 0x00199aaau, 0x00000000u,
  0x00000000u, 0xaa991000u, 0x000199aau, 0x00000000u,
  0x00000000u, 0x99910000u, 0x00001999u, 0x00000000u,
  0x00000000u, 0x11100000u, 0x00000111u, 0x00000000u,
  0x00000000u, 0x00000000u, 0x00000000u, 0x00000000u,
  0x00000000u, 0x00000000u, 0x00000000u, 0x00000000u,
  0x00000000u, 0x00000000u, 0x00000000u, 0x00000000u,
  0x00000000u, 0x00000000u, 0x00000000u, 0x00000000u,
  0x00000000u, 0x00000000u, 0x00000000u, 0x00000000u,
  0x00000000u, 0x00000000u, 0x00000000u, 0x00000000u,
  0x00000000u, 0x00000000u, 0x00000000u, 0x00000000u,
  0x00000000u, 0x00000000u, 0x00000000u, 0x00000000u,
  0x00000000u, 0x00000000u, 0x00000000u, 0x00000000u,
  0x00000000u, 0x00000000u, 0x00000000u, 0x00000000u,
  0x00000000u, 0x00000000u, 0x00000000u, 0x00000000u,
  0x00000000u, 0x00000000u, 0x00000000u, 0x00000000u,
  0x00000000u, 0x00000000u, 0x00000000u, 0x00000000u,
  0x00000000u, 0x00000000u, 0x00000000u, 0x00000000u,
  0x00000000u, 0x10000000u, 0x00000001u, 0x00000000u,
  0x00000000u, 0x41000000u, 0x00000014u, 0x00000000u,
  0x00000000u, 0x44100000u, 0x00000144u, 0x00000000u,
  0x00000000u, 0x54111000u, 0x00011145u, 0x00000000u,
  0x00000000u, 0x58444111u, 0x11144485u, 0x00000000u,
  0x11100000u, 0x78877444u, 0x44477887u, 0x00000111u,
  0x44411100u, 0x78467777u, 0x77776487u, 0x00111444u,
  0x77444410u, 0x75466657u, 0x75666457u, 0x01444477u,
  0x57777441u, 0x75466665u, 0x56666457u, 0x14477775u,
  0x65557751u, 0x75466666u, 0x66666457u, 0x15775556u,
  0x66555455u, 0x75466666u, 0x66666457u, 0x55455566u,
  0x65554555u, 0x55466666u, 0x66666455u, 0x55545556u,
  0x65554415u, 0x55411666u, 0x66611455u, 0x51445556u,
  0x55554411u, 0x55410116u, 0x61101455u, 0x11445555u,
  0x14544100u, 0x55410001u, 0x10001455u, 0x00144541u,
  0x01114100u, 0x44100000u, 0x00000144u, 0x00141110u,
  0x00001000u, 0x64100000u, 0x00000146u, 0x00010000u,
  0x00000000u, 0x64100000u, 0x00000146u, 0x00000000u,
  0x00000000u, 0x64100000u, 0x00000146u, 0x00000000u,
  0x00000000u, 0x64100000u, 0x00000146u, 0x00000000u,
  0x00000000u, 0x64100000u, 0x00000146u, 0x00000000u,
  0x00000000u, 0x64100000u, 0x00000146u, 0x00000000u,
  0x00000000u, 0x64100000u, 0x00000146u, 0x00000000u,
  0x00000000u, 0x64100000u, 0x00000146u, 0x00000000u,
  0x00000000u, 0x64100000u, 0x00000146u, 0x00000000u,
  0x00000000u, 0x41000000u, 0x00000014u, 0x00000000u,
  0x00000000u, 0x00000000u, 0x00000000u, 0x00000000u,
  0x00000000u, 0x00000000u, 0x00000000u, 0x00000000u,
  0x00000000u, 0x00000000u, 0x00000000u, 0x00000000u,
  0x00000000u, 0x00000000u, 0x00000000u, 0x00000000u,
  0x00000000u, 0x00000000u, 0x00000000u, 0x00000000u,
  0x00000000u, 0x00000000u, 0x00000000u, 0x00000000u,
  0x00000000u, 0x00000000u, 0x00000000u, 0x00000000u,
  0x00001100u, 0x00000000u, 0x00000000u, 0x00110000u,
  0x0001ab10u, 0x00000000u, 0x00000000u, 0x01ba1000u,
  0x011aab10u, 0x11000000u, 0x00000011u, 0x01baa110u,
  0x1aaa11b1u, 0x99100000u, 0x00000199u, 0x1b11aaa1u,
  0xaa1101b1u, 0xa9910001u, 0x1000199au, 0x1b1011aau,
  0x1111001bu, 0xac99111au, 0xa11199cau, 0xb1001111u,
  0x1aab101bu, 0x8cc91aa1u, 0x1aa19cc8u, 0xb101baa1u,
  0xaa1bb101u, 0x88aa9aaau, 0xaaa9aa88u, 0x101bb1aau,
  0x1101b100u, 0x88aa9aa1u, 0x1aa9aa88u, 0x001b1011u,
  0x0001bb10u, 0x8baa9111u, 0x1119aab8u, 0x01bb1000u,
  0x11001b10u, 0xbbaa9aaau, 0xaaa9aabbu, 0x01b10011u,
  0xab100100u, 0xbbaa911au, 0xa119aabbu, 0x001001bau,
  0x1bb10000u, 0xbaa9a101u, 0x101a9aabu, 0x00001bb1u,
  0x01bb1000u, 0xaa99aa10u, 0x01aa99aau, 0x0001bb10u,
  0x001b1000u, 0xa8911aa1u, 0x1aa1198au, 0x0001b100u,
  0x00010000u, 0x981001a1u, 0x1a100189u, 0x00001000u,
  0x10000000u, 0x1181001bu, 0xb1001811u, 0x00000001u,
  0xb1000000u, 0x01810001u, 0x10001810u, 0x0000001bu,
  0x1b100000u, 0x00100000u, 0x00000100u, 0x000001b1u,
  0x01000000u, 0x00000000u, 0x00000000u, 0x00000010u,
  0x00000000u, 0x00000000u, 0x00000000u, 0x00000000u,
  0x00000000u, 0x00000000u, 0x00000000u, 0x00000000u,
  0x00000000u, 0x00000000u, 0x00000000u, 0x00000000u,
  0x00000000u, 0x00000000u, 0x00000000u, 0x00000000u,
  0x00000000u, 0x00000000u, 0x00000000u, 0x00000000u,
  0x00000000u, 0x00000000u, 0x00000000u, 0x00000000u,
  0x00000000u, 0x00000000u, 0x00000000u, 0x00000000u,
  0x00000000u, 0x00000000u, 0x00000000u, 0x00000000u,
  0x00000000u, 0x00000000u, 0x00000000u, 0x00000000u,
  0x00000000u, 0x00000000u, 0x00000000u, 0x00000000u,
  0x00000000u, 0x00000000u, 0x00000000u, 0x00000000u,
  0x00000000u, 0x11110000u, 0x00001111u, 0x00000000u,
  0x00000000u, 0x35551100u, 0x00115553u, 0x00000000u,
  0x00000000u, 0x55445510u, 0x01554455u, 0x00000000u,
  0x00000000u, 0x76554551u, 0x15545567u, 0x00000000u,
  0x10000000u, 0x76654455u, 0x55445667u, 0x00000001u,
  0x10000000u, 0x86555435u, 0x53455568u, 0x00000001u,
  0x10000000u, 0x88554435u, 0x53445588u, 0x00000001u,
  0x10000000u, 0x85554435u, 0x53445558u, 0x00000001u,
  0x10000000u, 0x55444455u, 0x55444455u, 0x00000001u,
  0x00000000u, 0x44444551u, 0x15544444u, 0x00000000u,
  0x00000000u, 0x44445510u, 0x01554444u, 0x00000000u,
  0x00000000u, 0x35541141u, 0x14114553u, 0x00000000u,
  0x00000000u, 0x11441141u, 0x14114411u, 0x00000000u,
  0x00000000u, 0x41410141u, 0x14101414u, 0x00000000u,
  0x00000000u, 0x41410141u, 0x14101414u, 0x00000000u,
  0x00000000u, 0x41410141u, 0x14101414u, 0x00000000u,
  0x00000000u, 0x44100141u, 0x14100144u, 0x00000000u,
  0x00000000u, 0x44100141u, 0x14100144u, 0x00000000u,
  0x00000000u, 0x44100141u, 0x14100144u, 0x00000000u,
  0x00000000u, 0x44100141u, 0x14100144u, 0x00000000u,
  0x00000000u, 0x41000141u, 0x14100014u, 0x00000000u,
  0x00000000u, 0x41000141u, 0x14100014u, 0x00000000u,
  0x00000000u, 0x41000141u, 0x14100014u, 0x00000000u,
  0x00000000u, 0x10000010u, 0x01000001u, 0x00000000u,
  0x00000000u, 0x00000000u, 0x00000000u, 0x00000000u,
  0x00000000u, 0x00000000u, 0x00000000u, 0x00000000u,
  0x00000000u, 0x00000000u, 0x00000000u, 0x00000000u,
  0x00000000u, 0x00000000u, 0x00000000u, 0x00000000u,
  0x00000000u, 0x00000000u, 0x00000000u, 0x00000000u,
  0x00000000u, 0x11100000u, 0x00000111u, 0x00000000u,
  0x00000000u, 0xffe11000u, 0x00011effu, 0x00000000u,
  0x00000000u, 0xffffe100u, 0x001effffu, 0x00000000u,
  0x00000000u, 0xeeeffe10u, 0x01effeeeu, 0x00000000u,
  0x00000000u, 0xeeeefe10u, 0x01efeeeeu, 0x00000000u,
  0x00000000u, 0xeeeeffe1u, 0x1effeeeeu, 0x00000000u,
  0x00000000u, 0xeeeeefe1u, 0x1efeeeeeu, 0x00000000u,
  0x10000000u, 0xee111ffeu, 0xeff111eeu, 0x00000001u,
  0x10000000u, 0xe11111feu, 0xef11111eu, 0x00000001u,
  0x10000000u, 0xe15551feu, 0xef15551eu, 0x00000001u,
  0x10000000u, 0xe15551eeu, 0xee15551eu, 0x00000001u,
  0x10000000u, 0x1f151feeu, 0xeef151f1u, 0x00000001u,
  0x00000000u, 0x1ffffee1u, 0x1eeffff1u, 0x00000000u,
  0x00000000u, 0x11fffee1u, 0x1eefff11u, 0x00000000u,
  0x00000000u, 0xffffee10u, 0x01eeffffu, 0x00000000u,
  0x00000000u, 0xeeeeee10u, 0x01eeeeeeu, 0x00000000u,
  0x00000000u, 0xf1e1e100u, 0x001e1e1fu, 0x00000000u,
  0x00000000u, 0x1111e100u, 0x001e1111u, 0x00000000u,
  0x00000000u, 0xf1f1e100u, 0x001e1f1fu, 0x00000000u,
  0x00000000u, 0xf1f1e100u, 0x001e1f1fu, 0x00000000u,
  0x00000000u, 0xf1e11000u, 0x00011e1fu, 0x00000000u,
  0x00000000u, 0xeee10000u, 0x00001eeeu, 0x00000000u,
  0x00000000u, 0x11100000u, 0x00000111u, 0x00000000u,
  0x00000000u, 0x00000000u, 0x00000000u, 0x00000000u,
  0x00000000u, 0x00000000u, 0x00000000u, 0x00000000u,
  0x00000000u, 0x00000000u, 0x00000000u, 0x00000000u,
  0x00000000u, 0x00000000u, 0x00000000u, 0x00000000u,
  0x00000000u, 0x00000000u, 0x00000000u, 0x00000000u,
  0x00000000u, 0x00000000u, 0x00000000u, 0x00000000u
);

// Shared 16-colour palette for the sprite atlas (index 0 is transparent).
const SPRITE_PALETTE: array<vec3<f32>, 16> = array<vec3<f32>, 16>(
  vec3<f32>(0.000, 0.000, 0.000), // 0 transparent
  vec3<f32>(0.035, 0.020, 0.070), // 1 outline
  vec3<f32>(0.110, 0.045, 0.160), // 2 deep purple
  vec3<f32>(0.240, 0.080, 0.280), // 3 purple
  vec3<f32>(0.480, 0.100, 0.330), // 4 magenta dim
  vec3<f32>(0.850, 0.160, 0.420), // 5 magenta
  vec3<f32>(1.000, 0.360, 0.620), // 6 hot pink
  vec3<f32>(1.000, 0.700, 0.850), // 7 pink high
  vec3<f32>(1.000, 1.000, 1.000), // 8 white
  vec3<f32>(0.020, 0.070, 0.110), // 9 deep teal
  vec3<f32>(0.050, 0.260, 0.320), // a teal
  vec3<f32>(0.130, 0.760, 0.800), // b cyan
  vec3<f32>(0.650, 1.000, 1.000), // c ice
  vec3<f32>(0.130, 0.070, 0.020), // d amber dim
  vec3<f32>(0.650, 0.330, 0.060), // e amber
  vec3<f32>(1.000, 0.820, 0.300), // f gold
);

const ATLAS_PLAYER: u32 = 0u;
const ATLAS_WASP: u32 = 128u;
const ATLAS_BOSS: u32 = 256u;
const ATLAS_POD: u32 = 384u;
const ATLAS_MANTA: u32 = 512u;
const ATLAS_SPIDER: u32 = 640u;
const ATLAS_JELLY: u32 = 768u;
const ATLAS_SKULL: u32 = 896u;

// ===========================================================================
// math helpers
// ===========================================================================
fn hash11(n: f32) -> f32 {
  return fract(sin(n * 127.1) * 43758.5453);
}

fn hash21(p: vec2<f32>) -> f32 {
  return fract(sin(dot(p, vec2<f32>(127.1, 311.7))) * 43758.5453);
}

fn rot(a: f32) -> mat2x2<f32> {
  let c = cos(a);
  let s = sin(a);
  return mat2x2<f32>(c, s, -s, c);
}

fn sd_box(p: vec2<f32>, b: vec2<f32>) -> f32 {
  let d = abs(p) - b;
  return length(max(d, vec2<f32>(0.0))) + min(max(d.x, d.y), 0.0);
}

fn sd_rhombus(p: vec2<f32>, r: f32) -> f32 {
  return (abs(p.x) + abs(p.y) - r) * 0.70710678;
}

fn sd_segment(p: vec2<f32>, a: vec2<f32>, b: vec2<f32>) -> f32 {
  let pa = p - a;
  let ba = b - a;
  let h = clamp(dot(pa, ba) / dot(ba, ba), 0.0, 1.0);
  return length(pa - ba * h);
}

fn sd_hexagon(p: vec2<f32>, r: f32) -> f32 {
  let k = vec2<f32>(-0.8660254, 0.5);
  var q = abs(p);
  q = q - 2.0 * min(dot(k, q), 0.0) * k;
  q = q - vec2<f32>(clamp(q.x, -k.y * r, k.y * r), r);
  return length(q) * sign(q.y);
}

// Value noise on the integer lattice, used for the scrolling nebula.
fn noise21(p: vec2<f32>) -> f32 {
  let i = floor(p);
  let f = fract(p);
  let u = f * f * (3.0 - 2.0 * f);
  return mix(
    mix(hash21(i), hash21(i + vec2<f32>(1.0, 0.0)), u.x),
    mix(hash21(i + vec2<f32>(0.0, 1.0)), hash21(i + vec2<f32>(1.0, 1.0)), u.x),
    u.y,
  );
}

fn fbm(p: vec2<f32>) -> f32 {
  var acc = 0.0;
  var amp = 0.5;
  var q = p;
  for (var i = 0u; i < 4u; i = i + 1u) {
    acc += amp * noise21(q);
    q = q * 2.03 + vec2<f32>(13.7, 7.1);
    amp = amp * 0.5;
  }
  return acc;
}

// ===========================================================================
// pixel-art sprites
// ===========================================================================
fn sprite_texel(atlas: u32, cell: vec2<i32>) -> u32 {
  if (cell.x < 0 || cell.y < 0 || cell.x >= 32 || cell.y >= 32) {
    return 0u;
  }
  let row = atlas + u32(cell.y) * 4u + u32(cell.x) / 8u;
  let shift = (u32(cell.x) % 8u) * 4u;
  return (SPRITE_ATLAS[row] >> shift) & 15u;
}

// Draw one sprite centred at `centre`, each sprite pixel `px` world units
// across. `bank` shears the lower rows sideways (a cheap banking pose that
// keeps the pixel grid crisp) and `rim` adds a neon silhouette when non-zero.
fn draw_sprite(
  p: vec2<f32>,
  centre: vec2<f32>,
  px: f32,
  atlas: u32,
  tint: vec3<f32>,
  bank: f32,
  rim: f32,
) -> vec4<f32> {
  // Bounding-box early out; every sprite fits inside 20 texels of its centre.
  let span = abs(p - centre) / (px * 20.0);
  if (max(span.x, span.y) > 1.0) {
    return vec4<f32>(0.0);
  }

  var local = (p - centre) / px + vec2<f32>(16.0, 16.0);
  local.x -= (local.y - 16.0) * bank * 0.18;
  let cell = vec2<i32>(floor(local));
  let index = sprite_texel(atlas, cell);
  if (index == 0u) {
    // Neon bloom hugging the silhouette: three cheap checks at growing
    // scale, then the result is blended as a translucent halo.
    var glow = 0.0;
    for (var k = 1u; k < 4u; k = k + 1u) {
      let fk = f32(k);
      let wide = (p - centre) / (px * (1.0 + fk * 0.8)) + vec2<f32>(16.0, 16.0);
      if (sprite_texel(atlas, vec2<i32>(floor(wide))) != 0u) {
        glow += (1.0 - fk * 0.3) * 0.5;
      }
    }
    glow *= 0.55 + rim;
    return vec4<f32>(tint * glow, glow * 0.7);
  }
  var col = SPRITE_PALETTE[index] * mix(vec3<f32>(1.0), tint, 0.12);
  // Top light: a lit edge wherever the pixel above is transparent.
  let above = sprite_texel(atlas, cell + vec2<i32>(0, -1));
  let left = sprite_texel(atlas, cell + vec2<i32>(-1, 0));
  let lit = select(0.0, 1.0, above == 0u) * 0.55 + select(0.0, 1.0, left == 0u) * 0.25;
  col += mix(tint, vec3<f32>(1.0), 0.5) * lit * 0.35;
  return vec4<f32>(col, 1.0);
}

// ===========================================================================
// background
// ===========================================================================
fn star_layer(p: vec2<f32>, t: f32, scale: f32, speed: f32, seed: f32, streak: f32) -> f32 {
  let q = vec2<f32>(p.x * scale, p.y * scale - t * speed);
  let cell = floor(q);
  let f = fract(q) - 0.5;
  let h = hash21(cell + vec2<f32>(seed, seed * 1.7));
  if (h < 0.74) {
    return 0.0;
  }
  let offset = vec2<f32>(hash21(cell + 11.1), hash21(cell + 27.3)) - 0.5;
  // `streak` < 1 stretches the star along the scroll direction.
  let rel = f - offset * 0.7;
  let d = length(rel * vec2<f32>(1.0, streak));
  let twinkle = 0.55 + 0.45 * sin(t * 2.0 + h * 50.0);
  let core = 1.0 - smoothstep(0.0, 0.07, d);
  let glint = max(0.0, 1.0 - abs(rel.x) * 16.0) * max(0.0, 1.0 - abs(rel.y) * 2.0);
  return (core + glint * 0.4) * twinkle * (0.35 + 0.65 * h);
}

fn nebula(p: vec2<f32>, t: f32) -> vec3<f32> {
  // The noise field itself scrolls downward with the starfield (≈0.12 world
  // units/s), so the clouds travel instead of just breathing.
  let q = vec2<f32>(p.x * 1.6, p.y * 2.4 - t * 0.29);
  let n = fbm(q);
  let n2 = fbm(q * 1.9 + vec2<f32>(5.2, 1.0));
  let mask = smoothstep(0.30, 0.75, n);
  let col = mix(vec3<f32>(0.20, 0.05, 0.32), vec3<f32>(0.03, 0.16, 0.30), n2);
  return col * mask;
}

// A diagonal milky band of dust and distant stars, scrolling with the field.
fn galaxy(p: vec2<f32>, t: f32) -> vec3<f32> {
  let q = vec2<f32>(p.x * 1.2 + p.y * 0.5, p.y * 2.6 - t * 0.13);
  let band = exp(-pow((p.x * 0.9 + p.y * 0.9 - 0.15) * 3.2, 2.0));
  let dust = fbm(q * 1.3);
  let stars = smoothstep(0.55, 0.9, fbm(q * 3.1 + vec2<f32>(4.0, 1.0))) * 0.6;
  let col = mix(vec3<f32>(0.10, 0.05, 0.20), vec3<f32>(0.05, 0.10, 0.22), dust);
  return col * band * (0.35 + dust * 0.9 + stars);
}

fn planet(p: vec2<f32>, centre: vec2<f32>, radius: f32, t: f32) -> vec3<f32> {
  let local = p - centre;
  let disc = length(local) - radius;
  let mask = 1.0 - smoothstep(-0.002, 0.001, disc);
  let lit = smoothstep(-0.2, 0.5, dot(normalize(local + 0.0001), normalize(vec2<f32>(0.7, 0.6))));
  let bands = 0.78 + 0.22 * sin(local.y * 60.0 + t * 0.05);
  let surface = mix(vec3<f32>(0.012, 0.010, 0.030), vec3<f32>(0.140, 0.075, 0.200), lit) * bands;
  let ring_d = abs(length(local * vec2<f32>(1.0, 3.4)) - radius * 1.65) - radius * 0.05;
  let ring = (1.0 - smoothstep(0.0, 0.004, ring_d)) * smoothstep(radius * 0.6, radius * 0.9, length(local));
  return surface * mask + vec3<f32>(0.10, 0.06, 0.15) * ring;
}

// Three concentric dashed rings turning at different speeds: a procedural
// mandala in the far distance. It drifts downward at far-parallax speed and
// wraps above the frame; the fade hides the wrap.
fn mandala(p: vec2<f32>, t: f32) -> vec3<f32> {
  let cy = -0.55 + fract(t * 0.028 / 1.9) * 1.9;
  let fade = smoothstep(-0.55, -0.20, cy) * (1.0 - smoothstep(1.05, 1.35, cy));
  let local = p - vec2<f32>(0.0, cy);
  let r = length(local);
  let a = atan2(local.y, local.x);
  var col = vec3<f32>(0.0);
  for (var i = 0u; i < 4u; i = i + 1u) {
    let fi = f32(i);
    let ring_r = 0.26 + fi * 0.11;
    let spin = t * (0.08 + fi * 0.05) * (1.0 - fi * 0.18);
    let dashes = 0.5 + 0.5 * cos(a * (12.0 + fi * 8.0) + spin * 6.0);
    let ring = 1.0 - smoothstep(0.0, 0.0025 + fi * 0.0008, abs(r - ring_r));
    let glyph = pow(dashes, 12.0);
    col += mix(vec3<f32>(0.45, 0.24, 0.08), vec3<f32>(0.24, 0.12, 0.50), fi * 0.33)
      * ring * (0.16 + glyph * 0.65);
  }
  return col * fade;
}

// ===========================================================================
// bullets
// ===========================================================================
struct Bullet {
  pos: vec2<f32>,
  dir: vec2<f32>,
  radius: f32,
  // 0 orb, 1 diamond, 2 needle, 3 ring, 4 petal, 5 star, 6 hex,
  // 7 crescent, 8 eye, 9 bolt, 10 plasma, 11 fire, 12 ice, 13 glint.
  kind: u32,
  colour: vec3<f32>,
  heat: f32,
  spin: f32,
};

fn bullet_shape(kind: u32, local: vec2<f32>, angle: f32, radius: f32) -> f32 {
  let q = rot(-angle) * local;
  if (kind == 0u) {
    return length(local) - radius;
  } else if (kind == 1u) {
    return sd_rhombus(q, radius * 1.25);
  } else if (kind == 2u) {
    return length(q * vec2<f32>(1.0, 3.2)) - radius;
  } else if (kind == 3u) {
    return abs(length(local) - radius) - radius * 0.26;
  } else if (kind == 4u) {
    let a = atan2(local.y, local.x);
    return length(local) - radius * (0.55 + 0.45 * abs(cos(a * 2.0 + angle)));
  } else if (kind == 5u) {
    let a = atan2(local.y, local.x);
    return length(local) - radius * (0.58 + 0.42 * cos(a * 5.0 + angle));
  } else if (kind == 6u) {
    return sd_hexagon(q, radius * 1.05);
  } else if (kind == 7u) {
    return max(length(local) - radius, -(length(local - vec2<f32>(radius * 0.5, 0.0)) - radius * 0.82));
  } else if (kind == 9u) {
    // Lightning bolt: a jagged tapering core plus a forked branch.
    let along = clamp(q.y / (radius * 5.0), -1.0, 1.0);
    let jag = sin(q.y * 55.0 + angle * 9.0) * radius * 0.40 * (1.0 - abs(along));
    let taper = radius * (0.55 - 0.35 * abs(along));
    var d = length(vec2<f32>(q.x - jag, max(abs(q.y) - radius * 5.0, 0.0))) - taper;
    let fork_at = vec2<f32>(0.0, radius * 1.4);
    let fork_dir = vec2<f32>(cos(angle + 2.4), sin(angle + 2.4));
    d = min(d, sd_segment(q, fork_at, fork_at + fork_dir * radius * 2.4) - radius * 0.16);
    return d;
  } else if (kind == 10u) {
    // Plasma orb: a lumpy core with four short filaments.
    let a = atan2(q.y, q.x);
    var d = length(q) - radius * (0.82 + 0.12 * sin(a * 6.0 + angle));
    for (var i = 0u; i < 4u; i = i + 1u) {
      let fa = angle + f32(i) * 1.9;
      let dirv = vec2<f32>(cos(fa), sin(fa));
      let tip = dirv * radius * (1.4 + 0.35 * sin(angle * 2.7 + f32(i)));
      d = min(d, sd_segment(q, dirv * radius * 0.5, tip) - radius * 0.10);
    }
    return d;
  } else if (kind == 11u) {
    // Fireball: a licking teardrop with a wavy edge.
    let k = clamp(q.y / (radius * 3.0), -1.0, 1.0);
    let w = radius * (1.0 - 0.65 * max(k, 0.0)) * (1.0 + 0.16 * sin(q.y * 80.0 + angle * 5.0));
    return length(vec2<f32>(q.x, max(abs(q.y) - radius * 2.0, 0.0))) - w;
  } else if (kind == 12u) {
    // Ice crystal: a six-point shard.
    let a = atan2(q.y, q.x);
    let spike = radius * (0.35 + 0.65 * pow(abs(cos(a * 3.0)), 6.0));
    return length(q) - spike;
  } else if (kind == 13u) {
    // Sparkle glint: two thin crossing lances over a small core.
    let d1 = length(q * vec2<f32>(1.0, 7.0)) - radius * 0.95;
    let d2 = length(q * vec2<f32>(7.0, 1.0)) - radius * 0.95;
    return min(min(d1, d2), length(q) - radius * 0.28);
  }
  return min(abs(length(local) - radius) - radius * 0.20, length(local) - radius * 0.30);
}

// The pixelfx bullet: a hard white rim, a saturated band, a white-hot core,
// a comet tail, orbiting micro-sparks, and an ink mask in alpha so the
// caller can punch a dark edge under it.
fn bullet_hit(p: vec2<f32>, b: Bullet) -> vec4<f32> {
  let local = p - b.pos;
  // Early out: most bullets are far from most pixels.
  if (dot(local, local) > b.radius * b.radius * 225.0) {
    return vec4<f32>(0.0);
  }
  let angle = atan2(b.dir.y, b.dir.x) + b.spin;
  let d = bullet_shape(b.kind, local, angle, b.radius);

  let inside = clamp(-d / max(b.radius, 0.0001), 0.0, 1.0);
  let filled = 1.0 - smoothstep(-0.0006, 0.0006, d);
  // Hard 1px rim, a solid coloured body and a white-hot centre layered on
  // top of the body, so there is no dark gap between them.
  let rim = filled * (1.0 - smoothstep(0.0, 0.12, inside));
  let body = filled * smoothstep(0.02, 0.35, inside);
  let hot = filled * smoothstep(0.55, 0.92, inside);
  let halo = max(0.0, 1.0 - max(d, 0.0) / (b.radius * 3.0));

  // Short comet tail, only on the larger rounds and kept subtle.
  var tail = 0.0;
  let speed = length(b.dir);
  if (speed > 0.01 && b.radius > 0.009) {
    let back = -(b.dir / speed) * b.radius * 3.5;
    let td = sd_segment(local, vec2<f32>(0.0), back) - b.radius * 0.34;
    tail = max(0.0, 1.0 - max(td, 0.0) / (b.radius * 1.4));
  }

  // Orbiting micro-sparks only on the biggest rounds, dimmed right down.
  var sparks = 0.0;
  if (b.radius > 0.0125) {
    for (var k = 0u; k < 2u; k = k + 1u) {
      let a = b.spin * 1.7 + f32(k) * TAU / 2.0;
      let sp = vec2<f32>(cos(a), sin(a)) * b.radius * 1.5;
      sparks += max(0.0, 1.0 - length(local - sp) / (b.radius * 0.30));
    }
  }

  let glow = b.colour * (body * 1.05 + halo * halo * 0.22 + tail * tail * 0.22 + sparks * 0.25)
    + vec3<f32>(1.0) * (rim * 0.65 + hot * 1.15)
    + mix(b.colour, vec3<f32>(1.0), 0.6) * hot * 0.4;
  let ink = 1.0 - smoothstep(0.0, b.radius * 0.30, abs(d));
  return vec4<f32>(glow * b.heat, ink);
}

fn flame(p: vec2<f32>, base: vec2<f32>, len: f32, width: f32, t: f32) -> vec3<f32> {
  let local = p - base;
  if (local.y < 0.0 || local.y > len) {
    return vec3<f32>(0.0);
  }
  let k = local.y / len;
  let w = width * (1.0 - k) * (0.85 + 0.15 * sin(local.y * 420.0 + t * 30.0));
  let d = abs(local.x) - w;
  let core = 1.0 - smoothstep(0.0, w * 0.7, max(d, 0.0));
  let col = mix(vec3<f32>(0.35, 0.9, 1.0), vec3<f32>(1.0, 0.55, 0.12), k);
  return col * core * (1.0 - k) * 1.6;
}

// A bullet's hit: a star stretched along the bounce, a ring, hot sparks,
// chips and dust in the surface's colour.
fn impact(p: vec2<f32>, centre: vec2<f32>, angle: f32, phase: f32, colour: vec3<f32>) -> vec3<f32> {
  let local = p - centre;
  let q = rot(-angle) * local;
  let life = 1.0 - phase;
  // Star stretched along the impact direction.
  let star = length(q * vec2<f32>(1.0, 3.4)) - 0.011 * life;
  let core = 1.0 - smoothstep(0.0, 0.0018, max(star, 0.0));
  // Expanding ring.
  let ring = 1.0 - smoothstep(0.0, 0.0022, abs(length(local) - phase * 0.045));
  // Hot sparks thrown back along the bounce.
  var sparks = 0.0;
  for (var i = 0u; i < 5u; i = i + 1u) {
    let fi = f32(i);
    let a = angle + PI + (hash11(fi + centre.x * 91.0) - 0.5) * 2.4;
    let sp = vec2<f32>(cos(a), sin(a)) * phase * (0.015 + hash11(fi * 3.7) * 0.045);
    sparks += max(0.0, 1.0 - length(local - sp) / 0.0035) * life;
  }
  // Chips and dust in the surface colour.
  var chips = 0.0;
  for (var i = 0u; i < 3u; i = i + 1u) {
    let fi = f32(i);
    let a = hash11(fi * 5.3 + centre.y * 31.0) * TAU;
    let sp = vec2<f32>(cos(a), sin(a) + 0.6) * phase * (0.02 + hash11(fi * 9.1) * 0.03);
    chips += (1.0 - smoothstep(0.0, 0.0025, length(local - sp))) * life;
  }
  let dust = exp(-abs(length(local) - phase * 0.03) * 90.0) * life * 0.25;
  return mix(colour, vec3<f32>(1.0), core) * core * life * 1.6
    + colour * (ring * 0.6 + sparks * 0.9 + chips * 0.5)
    + vec3<f32>(0.35, 0.25, 0.30) * dust;
}

// A blast: white-hot flash, a fireball cooling into smoke, chunks thrown in
// arcs, a shockwave, rolling dust and a scorch left behind.
fn explosion(p: vec2<f32>, centre: vec2<f32>, phase: f32, seed: f32) -> vec3<f32> {
  let local = p - centre;
  let r = length(local);
  let life = 1.0 - phase;

  // White-hot flash at the very start.
  let flash = max(0.0, 1.0 - phase * 6.0) * exp(-r * 26.0);

  // Fireball cooling from gold to red, then smoke.
  let radius = phase * 0.20;
  let ball = 1.0 - smoothstep(0.0, 0.030, abs(r - radius * 0.65));
  let heat = max(0.0, 1.0 - phase * 1.6);
  let fire = mix(vec3<f32>(1.0, 0.85, 0.40), vec3<f32>(1.0, 0.30, 0.08), phase) * ball * heat;
  let smoke = vec3<f32>(0.10, 0.06, 0.12) * ball * smoothstep(0.35, 0.85, phase) * 0.9;

  // Shockwave ring.
  let ring = (1.0 - smoothstep(0.0, 0.005, abs(r - phase * 0.26))) * life;

  // Chunks thrown in arcs, falling back under gravity.
  var chunks = 0.0;
  for (var i = 0u; i < 7u; i = i + 1u) {
    let fi = f32(i);
    let a = hash11(fi + seed) * TAU;
    let sp = centre + vec2<f32>(cos(a), sin(a)) * phase * (0.08 + hash11(fi * 3.1 + seed) * 0.10)
      + vec2<f32>(0.0, phase * phase * 0.06);
    let sz = 0.0022 + hash11(fi * 7.7) * 0.0018;
    chunks += (1.0 - smoothstep(0.0, sz, length(p - sp))) * life;
  }

  // Dust rolling outwards and a scorch settling.
  let dust = exp(-abs(r - phase * 0.16) * 26.0) * life * 0.20;
  let scorch = exp(-r * 55.0) * smoothstep(0.2, 0.9, phase) * 0.35;

  return vec3<f32>(1.0) * flash * 2.2
    + fire
    + smoke
    + vec3<f32>(1.0, 0.60, 0.20) * ring * 1.4
    + vec3<f32>(1.0, 0.50, 0.20) * chunks * 0.9
    + vec3<f32>(0.40, 0.28, 0.32) * dust
    - vec3<f32>(0.10, 0.04, 0.02) * scorch;
}

// The interceptor's position as a function of time, so afterimages and dust
// can sample where it was a few frames ago.
fn interceptor_at(tt: f32, bass: f32) -> vec2<f32> {
  return vec2<f32>(
    sin(tt * 1.1) * 0.30 + sin(tt * 2.7) * 0.05 + sin(tt * 5.0) * bass * 0.015,
    0.83 + sin(tt * 0.9) * 0.008,
  );
}

// A holy-light pillar: a straight column of stepped, dithered light rising
// from the interceptor. Wider, flat-sided bands instead of a tapered blade.
fn holy_column(
  p: vec2<f32>,
  base: vec2<f32>,
  height: f32,
  width: f32,
  t: f32,
  energy: f32,
) -> vec3<f32> {
  let local = p - base;
  if (local.y > 0.02 || local.y < -height) {
    return vec3<f32>(0.0);
  }
  let x = abs(local.x);
  let k = clamp(-local.y / height, 0.0, 1.0);

  // Hard-edged bands: white core, warm inner, gold mid, violet fringe.
  let w0 = width;
  let w1 = width * 2.3;
  let w2 = width * 4.6;
  let w3 = width * 8.5;

  // Per-pixel dither erodes the outer bands into a shimmering pixel edge.
  let cell = floor(p * vec2<f32>(170.0, 170.0));
  let checker = fract((cell.x + cell.y) * 0.5) * 2.0;
  let shimmer = 0.6 + 0.4 * sin(local.y * 55.0 - t * 9.0 + sin(local.x * 30.0));

  var col = vec3<f32>(0.0);
  col += vec3<f32>(1.0, 0.99, 0.94) * (1.0 - step(w0, x)) * 2.6;
  col += vec3<f32>(1.0, 0.93, 0.62) * (1.0 - step(w1, x)) * 1.15 * shimmer;
  col += vec3<f32>(1.0, 0.72, 0.28) * (1.0 - step(w2, x)) * 0.42 * mix(0.55, 1.0, checker);
  col += vec3<f32>(0.72, 0.50, 1.0) * (1.0 - step(w3, x)) * 0.13 * checker;

  // Rising motes inside the pillar.
  for (var i = 0u; i < 4u; i = i + 1u) {
    let fi = f32(i);
    let yy = -fract(t * 0.22 + fi * 0.25) * height;
    let xx = sin(fi * 2.1 + t * 0.7) * width * 1.5;
    let d = length(local - vec2<f32>(xx, yy));
    col += vec3<f32>(1.0, 0.90, 0.62) * max(0.0, 1.0 - d / (width * 0.8)) * 0.7;
  }

  // Soft head and tail so the column doesn't end on a hard cut.
  let head = 1.0 - smoothstep(0.65, 1.0, k);
  let foot = smoothstep(0.0, 0.03, -local.y);
  return col * head * foot * (0.35 + energy);
}

// Hex-cell dome shield: a hemisphere of cells that forms from the rim,
// ripples with the audio and sparks where rounds hit it.
fn shield_dome(
  p: vec2<f32>,
  centre: vec2<f32>,
  radius: f32,
  t: f32,
  energy: f32,
) -> vec3<f32> {
  let local = p - centre;
  // Only the forward hemisphere above the interceptor.
  if (local.y > radius * 0.30) {
    return vec3<f32>(0.0);
  }
  let d = length(local) - radius;
  if (abs(d) > radius * 0.40) {
    return vec3<f32>(0.0);
  }
  let a = atan2(local.y, local.x);
  // Arc length across the forward hemisphere, 0 at the left rim.
  let arc = (a + PI) * radius;

  // Three line families make a hex lattice across the dome shell.
  let s = radius * 0.24;
  let l1 = abs(fract((arc + d * 0.577) / s) - 0.5);
  let l2 = abs(fract((arc - d * 0.577) / s) - 0.5);
  let l3 = abs(fract(d / (s * 0.866)) - 0.5);
  let edge = 1.0 - smoothstep(0.30, 0.50, min(min(l1, l2), l3));

  let cell = vec2<f32>(floor(arc / s), floor(d / (s * 0.866)));
  let h = hash21(cell);
  // Cells form in a travelling wave, then breathe with the audio.
  let form = smoothstep(0.15, 0.65, sin(t * 0.8 + h * 6.283 + d * 12.0) * 0.5 + 0.5);
  let shell = 1.0 - smoothstep(0.0, radius * 0.34, abs(d));

  var col = vec3<f32>(0.35, 0.85, 1.0) * edge * (0.22 + 0.55 * form) * shell;
  // Bright rim along the shell itself.
  col += vec3<f32>(0.55, 0.95, 1.0) * (1.0 - smoothstep(0.0, 0.0022, abs(d))) * 0.45;
  col += vec3<f32>(0.20, 0.50, 1.0) * h * form * shell * 0.22;

  // Impact sparks at drifting points on the dome.
  for (var i = 0u; i < 3u; i = i + 1u) {
    let fi = f32(i);
    let hit_a = -2.6 + 1.3 * fract(t * 0.17 + fi * 0.37);
    let hit = centre + vec2<f32>(cos(hit_a), sin(hit_a)) * radius;
    let sp = max(0.0, 1.0 - length(p - hit) / (radius * 0.12))
      * (0.5 + 0.5 * sin(t * 20.0 + fi * 2.0));
    col += vec3<f32>(1.0, 0.95, 0.70) * sp * 1.1;
  }

  return col * (0.5 + energy);
}

// Audio-driven special weapons around the interceptor: a bass pillar, mid
// side lasers, treble petals and a kick nova. Each band scales its own
// system, so the loadout follows the music instead of a clock.
fn player_weapons(
  p: vec2<f32>,
  player: vec2<f32>,
  t: f32,
  bass: f32,
  mid: f32,
  treble: f32,
  kick: f32,
) -> vec3<f32> {
  var col = vec3<f32>(0.0);

  // Bass: the holy-light pillar, a flat-sided column rather than a blade.
  if (bass > 0.02) {
    let base = player + vec2<f32>(0.0, -0.04);
    let width = 0.0030 + bass * 0.0085;
    col += holy_column(p, base, base.y, width, t, bass);
  }

  // Mid side lasers from the pods.
  if (mid > 0.02) {
    let len = 0.10 + mid * 0.35;
    for (var s = 0u; s < 2u; s = s + 1u) {
      let side = f32(s) * 2.0 - 1.0;
      let origin = player + vec2<f32>(side * 0.038, -0.004);
      let tip = origin + vec2<f32>(side * len, -len * 0.35);
      let d = sd_segment(p, origin, tip) - (0.003 + mid * 0.006);
      let core = 1.0 - smoothstep(0.0, 0.003, max(d, 0.0));
      let halo = max(0.0, 1.0 - abs(d) / 0.024);
      col += vec3<f32>(0.25, 0.85, 1.0) * (core * 1.3 + halo * halo * 0.5) * (0.4 + mid);
    }
  }

  // Treble petals orbiting the hull.
  if (treble > 0.02) {
    for (var i = 0u; i < 6u; i = i + 1u) {
      let fi = f32(i);
      let a = t * 3.0 + fi * TAU / 6.0;
      let orbit = 0.055 + treble * 0.03;
      let pos = player + vec2<f32>(cos(a) * orbit, sin(a) * orbit * 0.7 - 0.01);
      let r = 0.004 + treble * 0.004;
      let d = length(p - pos) - r;
      let core = 1.0 - smoothstep(0.0, r * 0.5, max(d, 0.0));
      let halo = max(0.0, 1.0 - abs(d) / (r * 4.0));
      col += vec3<f32>(1.0, 0.75, 0.25) * (core * 1.2 + halo * halo * 0.4) * (0.4 + treble);
    }
  }

  // Kick nova.
  let nova = length((p - player) * vec2<f32>(1.0, 1.25)) - (0.03 + kick * 0.16);
  col += vec3<f32>(1.0, 0.55, 0.80) * (1.0 - smoothstep(0.0, 0.006, abs(nova))) * kick * 1.6;

  return col;
}

// ===========================================================================
// the continuous game world: scrolling terrain, flyer and boss lifecycles
// ===========================================================================
// Everything here is a pure function of time `t` (and the aspect), so the
// game runs forever with no CPU state: each flyer slot owns a repeating
// cycle — warp in at the top in a hashed lane/skin, stream downward while
// weaving, take hits (flash ramps up as the burst approaches), die in an
// explosion whose wreckage keeps scrolling with the world, then sit empty
// until the replacement warps in. A minority of cycles are "passers" that
// are never shot down and fly clean past the interceptor out of the bottom.

const SCROLL_SPEED: f32 = 0.150;

// A top-down terrain grid locked to the world: horizontal lines stream
// downward at exactly SCROLL_SPEED (the flyers share this ground speed),
// plus dashed runway rails marking the playfield edges.
fn scroll_grid(p: vec2<f32>, scroll: f32, aspect: f32) -> vec3<f32> {
  let gp = vec2<f32>(p.x * 3.0, (p.y - scroll) * 7.0);
  let cell = abs(fract(gp) - 0.5);
  let gd = max(cell.x, cell.y);
  let line = smoothstep(0.44, 0.5, gd);
  var col = vec3<f32>(0.10, 0.30, 0.45) * line * 0.16;
  let rail_x = aspect * 0.44;
  let rail_d = abs(abs(p.x) - rail_x);
  let rail = exp(-rail_d * 140.0);
  let dash = 0.45 + 0.55 * step(0.5, fract((p.y - scroll) * 9.0));
  col += vec3<f32>(1.0, 0.62, 0.18) * rail * dash * 0.35;
  col += vec3<f32>(0.25, 0.80, 1.0) * exp(-rail_d * 40.0) * 0.05;
  return col;
}

struct Flyer {
  pos: vec2<f32>,
  atlas: u32,
  scale: f32,
  tint: vec3<f32>,
  alive: f32,
  flash: f32,
  spawn_glow: f32,
  death_pos: vec2<f32>,
  death_age: f32,
  bank: f32,
  seed: f32,
};

// The flight path for one cycle `u` (0 at the top edge, 1 below the bottom):
// a hashed lane, a weave that swells mid-descent and settles at the edges,
// and a constant descent so entry and exit read at the same ground speed.
fn flyer_path(slot: f32, cycle: f32, u: f32, aspect: f32, mid: f32) -> vec2<f32> {
  let h1 = hash11(slot * 17.13 + cycle * 131.7);
  let h2 = hash11(slot * 29.71 + cycle * 57.37 + 3.1);
  let h3 = hash11(slot * 43.97 + cycle * 71.13 + 7.7);
  let lane = (h1 - 0.5) * aspect * 0.82;
  let amp = 0.04 + h2 * 0.13;
  let freq = 1.25 + h3 * 2.25;
  let env = sin(PI * clamp(u, 0.0, 1.0));
  var x = lane + sin(u * freq * TAU + h1 * TAU) * amp * env;
  x += sin(u * 19.0 + slot * 2.13) * mid * 0.035 * env;
  let y = mix(-0.16, 1.18, u);
  return vec2<f32>(x, y);
}

fn flyer_at(slot: f32, t: f32, aspect: f32, mid: f32) -> Flyer {
  let spd = 0.102 + hash11(slot * 9.71) * 0.052;
  let dur = 1.34 / spd;
  let off = hash11(slot * 3.37) * dur;
  let lt = (t + off) / dur;
  let cycle = floor(lt);
  let u = fract(lt);

  let hd = hash11(slot * 13.73 + cycle * 97.31 + 1.7);
  let passer = hash11(slot * 23.17 + cycle * 41.93 + 5.3) < 0.22;
  let death_u = select(2.0, mix(0.36, 0.66, hd), !passer);
  let alive = select(0.0, 1.0, u < death_u);
  let pos = flyer_path(slot, cycle, u, aspect, mid);
  let death_pos = flyer_path(slot, cycle, min(death_u, 1.0), aspect, mid);
  let death_age = select(-1.0, (u - death_u) * dur, u >= death_u && !passer);

  // Hit flash: sparse knocks early, a strobing burst as the kill approaches.
  let ramp = select(0.0, smoothstep(death_u - 0.20, death_u, u), !passer);
  let pulse = 0.5 + 0.5 * sin(t * 11.3 + slot * 7.7);
  let flash = clamp(
    ramp * (0.30 + 0.70 * pulse)
      + (1.0 - ramp) * 0.14 * pulse * smoothstep(0.10, 0.30, u),
    0.0, 1.0,
  ) * alive;
  let spawn_glow = (1.0 - smoothstep(0.0, 0.045, u)) * alive;

  // Each replacement wears a new skin: wasp, manta, spider or jelly.
  let htype = hash11(slot * 31.3 + cycle * 61.7 + 9.1);
  var atlas = ATLAS_WASP;
  var tint = vec3<f32>(0.95, 0.35, 0.55);
  var scale = 0.0034;
  if (htype >= 0.25 && htype < 0.50) {
    atlas = ATLAS_MANTA;
    tint = vec3<f32>(0.55, 0.45, 1.0);
    scale = 0.0031;
  } else if (htype >= 0.50 && htype < 0.75) {
    atlas = ATLAS_SPIDER;
    tint = vec3<f32>(0.35, 0.95, 0.85);
    scale = 0.0026;
  } else if (htype >= 0.75) {
    atlas = ATLAS_JELLY;
    tint = vec3<f32>(0.95, 0.70, 0.30);
    scale = 0.0024;
  }
  let bank = sin(t * 2.0 + slot * 1.9) * 0.8;
  return Flyer(
    pos, atlas, scale, tint, alive, flash, spawn_glow, death_pos, death_age,
    bank, cycle * 101.0 + slot * 17.0,
  );
}

struct BossState {
  pos: vec2<f32>,
  alive: f32,
  health: f32,
  flash: f32,
  death_pos: vec2<f32>,
  death_age: f32,
  seed: f32,
}

const BOSS_CYCLE: f32 = 36.0;
const BOSS_DEATH_U: f32 = 0.80;

fn boss_pos_at(t_abs: f32, u: f32) -> vec2<f32> {
  let enter = smoothstep(0.0, 0.12, u);
  let x = sin(t_abs * 0.33) * 0.16 * enter + sin(t_abs * 0.11) * 0.05 * enter;
  let y = mix(-0.30, 0.15, enter) + sin(t_abs * 0.71) * 0.008 * enter;
  return vec2<f32>(x, y);
}

// One boss encounter per cycle: warp in from above, hover and sweep while
// health drains under the interceptor's fire, die at BOSS_DEATH_U, stay
// gone for the rest of the cycle, then re-enter at full health.
fn boss_at(t: f32) -> BossState {
  let lt = t / BOSS_CYCLE;
  let cycle = floor(lt);
  let u = fract(lt);
  let pos = boss_pos_at(t, u);
  let alive = select(0.0, 1.0, u < BOSS_DEATH_U);
  let drain = clamp(1.0 - (u - 0.10) / (BOSS_DEATH_U - 0.10), 0.0, 1.0);
  let health = select(0.0, select(drain, 1.0, u < 0.10), u < BOSS_DEATH_U);
  let pulse = 0.5 + 0.5 * sin(t * 9.1);
  let flash = clamp(smoothstep(0.50, BOSS_DEATH_U, u) * (0.25 + 0.75 * pulse), 0.0, 1.0) * alive;
  let death_pos = boss_pos_at((cycle + BOSS_DEATH_U) * BOSS_CYCLE, BOSS_DEATH_U);
  let death_age = select(-1.0, (u - BOSS_DEATH_U) * BOSS_CYCLE, u >= BOSS_DEATH_U);
  return BossState(pos, alive, health, flash, death_pos, death_age, cycle * 77.0 + 5.0);
}

// ===========================================================================
// frame
// ===========================================================================
@fragment fn fs_main(@builtin(position) position: vec4<f32>) -> @location(0) vec4<f32> {
  let uv = modv_uv(position.xy);
  let res = u.iResolution.xy;
  let aspect = res.x / max(res.y, 1.0);

  // ---- clock and audio -----------------------------------------------------
  let speed = max(props.u_speed.x, 0.05);
  let t = u.iTime * speed;
  let audio = props.u_audio.x;
  let bass = clamp(u.u_bass * audio, 0.0, 2.0);
  let mid = clamp(u.u_mid * audio, 0.0, 2.0);
  let treble = clamp(u.u_treble * audio, 0.0, 2.0);
  let kick = f32(u.u_kick) * clamp(audio, 0.0, 1.0);
  let glow = max(props.u_glow.x, 0.0);
  let density = clamp(props.u_density.x, 0.05, 1.0);

  // ---- playfield: x centred and aspect-corrected, y 0 (top) .. 1 (bottom) ---
  var p = vec2<f32>((uv.x - 0.5) * aspect, uv.y);
  let zoom = max(props.u_zoom.x, 0.2) * (1.0 + bass * 0.012 + kick * 0.008);
  p = (p - vec2<f32>(0.0, 0.5)) / zoom + vec2<f32>(0.0, 0.5);

  // Arcade shake, kept off the HUD.
  let shake = vec2<f32>(sin(t * 93.0), cos(t * 71.0)) * (kick * 0.005 + bass * 0.0012);
  p += shake;

  // ---- actors --------------------------------------------------------------
  // Six flyer slots cycle independently; slots 0/1 host the ring/spiral
  // emitters and the rest are pure traffic the player guns down (or not).
  let scroll = t * SCROLL_SPEED;
  var flyers: array<Flyer, 6>;
  for (var i = 0u; i < 6u; i = i + 1u) {
    flyers[i] = flyer_at(f32(i), t, aspect, mid);
  }
  let boss_state = boss_at(t);
  let boss = boss_state.pos;
  let enemy_a = flyers[0].pos;
  let enemy_b = flyers[1].pos;
  let player = interceptor_at(t, bass);
  let bank = clamp(cos(t * 1.1) * 0.5 + cos(t * 2.7) * 0.22, -1.0, 1.0);

  // ---- background ----------------------------------------------------------
  var rgb = vec3<f32>(0.020, 0.014, 0.055) * (1.0 - uv.y * 0.35);
  rgb += galaxy(p, t) * 1.1;
  rgb += nebula(p, t) * 1.4;
  rgb += scroll_grid(p, scroll, aspect);
  rgb += mandala(p, t) * 1.2;
  // Parallax star layers: ~0.04 / 0.09 / 0.19 world units/s (the near layer
  // outruns the terrain with streaks, the far layer lags behind it).
  rgb += vec3<f32>(0.55, 0.65, 1.0) * star_layer(p, t, 7.0, 0.30, 3.0, 1.0) * 0.90;
  rgb += vec3<f32>(0.85, 0.55, 0.75) * star_layer(p, t, 13.0, 1.20, 19.0, 1.0) * 0.70;
  rgb += vec3<f32>(1.0, 0.85, 0.65) * star_layer(p, t, 23.0, 4.40, 41.0, 0.45) * 0.70;
  // The planet drifts down at far-parallax speed and wraps off-screen.
  let planet_y = -0.35 + fract(t * 0.055 / 1.70) * 1.70;
  rgb += planet(p, vec2<f32>(0.74, planet_y), 0.30, t);

  // ---- boss aura, tendrils and eye (only while the boss is in play) -------
  let bd = length(p - boss);
  let ba = atan2(p.y - boss.y, p.x - boss.x);
  if (boss_state.alive > 0.5) {
    let aura_r = 0.16 + bass * 0.025 + sin(t * 1.7) * 0.004;
    let aura = 1.0 - smoothstep(0.0, 0.010, abs(bd - aura_r));
    let spokes = pow(0.5 + 0.5 * cos(ba * 12.0 + t * 0.9), 8.0);
    rgb += mix(vec3<f32>(1.0, 0.1, 0.3), vec3<f32>(0.4, 0.1, 1.0), 0.5 + 0.5 * sin(t * 0.7))
      * (aura * 0.8 + aura * spokes * 1.8);
    let aura_r2 = 0.20 + mid * 0.018;
    rgb += vec3<f32>(0.35, 0.55, 1.0) * (1.0 - smoothstep(0.0, 0.005, abs(bd - aura_r2))) * 0.5;
    let tendril_r = 0.245 + 0.020 * sin(ba * 7.0 + t * 2.0) + bass * 0.02;
    rgb += vec3<f32>(0.45, 0.15, 0.75) * (1.0 - smoothstep(0.0, 0.0035, abs(bd - tendril_r))) * 0.7;
  }

  // ---- characters ----------------------------------------------------------
  // Flyers: drawn while alive, flashing white as the killing burst lands,
  // warp-in glow on spawn; on death an explosion whose wreckage drifts
  // down with the world until the slot's replacement warps in.
  var spr = vec4<f32>(0.0);
  for (var i = 0u; i < 6u; i = i + 1u) {
    let f = flyers[i];
    if (f.alive > 0.5) {
      spr = draw_sprite(p, f.pos, f.scale, f.atlas, f.tint, f.bank, 0.0);
      rgb = mix(rgb, spr.rgb, spr.a);
      if (f.flash > 0.03) {
        rgb += vec3<f32>(1.0, 0.95, 0.85) * f.flash * exp(-length(p - f.pos) * 38.0) * 0.9;
        rgb += impact(p, f.pos + vec2<f32>(0.0, f.scale * 6.0), 1.57, fract(t * 2.9 + f.seed), vec3<f32>(1.0, 0.8, 0.4)) * f.flash * 0.8;
      }
      if (f.spawn_glow > 0.01) {
        rgb += f.tint * f.spawn_glow * exp(-length(p - f.pos) * 30.0) * 1.4;
      }
    }
    if (f.death_age >= 0.0 && f.death_age < 1.6) {
      let drift = f.death_pos + vec2<f32>(0.0, SCROLL_SPEED * f.death_age);
      let ph = clamp(f.death_age / 1.15, 0.0, 1.0);
      rgb += explosion(p, drift, ph, f.seed) * (0.9 + kick * 0.8) * glow;
    }
  }

  // Skull escorts flank the boss in play; when it dies they peel away and
  // dive past the interceptor out of the bottom.
  if (boss_state.alive > 0.5) {
    let skull_l = boss + vec2<f32>(-0.21 + sin(t * 1.3) * 0.02, 0.055 + cos(t * 1.9) * 0.01);
    let skull_r = boss + vec2<f32>(0.21 + sin(t * 1.1 + 2.0) * 0.02, 0.065 + sin(t * 1.6) * 0.01);
    spr = draw_sprite(p, skull_l, 0.0025, ATLAS_SKULL, vec3<f32>(0.95, 0.55, 0.35), sin(t * 2.2) * 0.5, 0.0);
    rgb = mix(rgb, spr.rgb, spr.a);
    spr = draw_sprite(p, skull_r, 0.0025, ATLAS_SKULL, vec3<f32>(0.65, 0.45, 1.0), sin(t * 2.0 + 1.0) * 0.5, 0.0);
    rgb = mix(rgb, spr.rgb, spr.a);
  } else if (boss_state.death_age >= 0.0 && boss_state.death_age < 3.2) {
    let dive = boss_state.death_age;
    let skull_l = boss_state.death_pos + vec2<f32>(-0.21 - 0.03 * dive, 0.055 + 0.38 * dive);
    let skull_r = boss_state.death_pos + vec2<f32>(0.21 + 0.03 * dive, 0.065 + 0.38 * dive);
    spr = draw_sprite(p, skull_l, 0.0025, ATLAS_SKULL, vec3<f32>(0.95, 0.55, 0.35), 0.4, 0.0);
    rgb = mix(rgb, spr.rgb, spr.a);
    spr = draw_sprite(p, skull_r, 0.0025, ATLAS_SKULL, vec3<f32>(0.65, 0.45, 1.0), -0.4, 0.0);
    rgb = mix(rgb, spr.rgb, spr.a);
  }

  // The boss eye itself, with dilating pupil, glint and hit flash — only
  // while alive; death is the double blast below.
  if (boss_state.alive > 0.5) {
    spr = draw_sprite(p, boss, 0.0075 + bass * 0.0005, ATLAS_BOSS, vec3<f32>(0.95, 0.20, 0.35), sin(t * 1.3) * 0.35, 0.6);
    rgb = mix(rgb, spr.rgb, spr.a);
    let pupil_r = 0.016 + bass * 0.010 + sin(t * 2.3) * 0.002;
    let pupil = 1.0 - smoothstep(0.0, 0.002, length(p - boss) - pupil_r);
    rgb *= 1.0 - pupil * 0.85;
    rgb += vec3<f32>(1.0, 0.9, 0.8)
      * (1.0 - smoothstep(0.0, 0.0028, length(p - boss - vec2<f32>(-0.006, -0.006)) - pupil_r * 0.22)) * 0.9;
    if (boss_state.flash > 0.03) {
      rgb += vec3<f32>(1.0, 0.95, 0.85) * boss_state.flash * exp(-length(p - boss) * 22.0) * 0.8;
    }
  }
  if (boss_state.death_age >= 0.0 && boss_state.death_age < 2.2) {
    let drift = boss_state.death_pos + vec2<f32>(0.0, SCROLL_SPEED * boss_state.death_age * 0.6);
    let ph = clamp(boss_state.death_age / 1.5, 0.0, 1.0);
    rgb += explosion(p, drift, ph, boss_state.seed) * (1.4 + kick) * glow;
    rgb += explosion(p, drift + vec2<f32>(0.09, 0.05), clamp(ph - 0.18, 0.0, 1.0), boss_state.seed + 3.0) * glow * 0.8;
  }

  // Option pods orbit the interceptor.
  for (var i = 0u; i < 4u; i = i + 1u) {
    let fi = f32(i);
    let orbit = t * 2.2 + fi * PI * 0.5;
    let pod = player + vec2<f32>(cos(orbit) * 0.075, sin(orbit * 1.3 + fi) * 0.028 - 0.008);
    spr = draw_sprite(p, pod, 0.0021, ATLAS_POD, vec3<f32>(0.55, 0.95, 1.0), 0.0, 0.0);
    rgb = mix(rgb, spr.rgb, spr.a);
  }

  // Dash afterimages: the interceptor's own pixels a few frames behind,
  // shaded from its sprite and fading out, with a skid of dust below.
  let vel = (interceptor_at(t, bass) - interceptor_at(t - 0.05, bass)) / 0.05;
  let skid = clamp(abs(vel.x) * 0.22, 0.0, 1.0);
  for (var i = 0u; i < 2u; i = i + 1u) {
    let fi = f32(i);
    let ghost = interceptor_at(t - 0.050 - fi * 0.045, bass);
    let fade = (0.20 - fi * 0.08) * (0.5 + clamp(treble, 0.0, 1.0));
    spr = draw_sprite(p, ghost, 0.0036, ATLAS_PLAYER, vec3<f32>(0.35, 0.75, 1.0), bank * 1.3, 0.0);
    rgb = mix(rgb, spr.rgb, spr.a * fade);
  }
  for (var i = 0u; i < 3u; i = i + 1u) {
    let fi = f32(i);
    let age = fract(t * 1.6 + fi * 0.33);
    let puff = player
      + vec2<f32>(-sign(vel.x) * age * 0.045 + (fi - 1.0) * 0.010, 0.036 + age * 0.018);
    let pr = 0.005 + age * 0.011;
    rgb += vec3<f32>(0.35, 0.40, 0.55)
      * (1.0 - smoothstep(0.0, pr, length(p - puff))) * (1.0 - age) * skid * 0.30;
  }

  spr = draw_sprite(p, player, 0.0036, ATLAS_PLAYER, vec3<f32>(0.60, 0.90, 1.0), bank, 0.5);
  rgb = mix(rgb, spr.rgb, spr.a);

  // Blink: on a kick the hull pulls apart into vertical light streaks.
  if (kick > 0.05) {
    for (var i = 0u; i < 3u; i = i + 1u) {
      let fi = f32(i);
      let off = (fi - 1.0) * 0.018;
      let d = sd_segment(p, player + vec2<f32>(off, -0.014), player + vec2<f32>(off * 1.7, 0.016));
      rgb += vec3<f32>(0.65, 0.95, 1.0) * (1.0 - smoothstep(0.0, 0.0022, d)) * kick * 0.65;
    }
  }

  // Muzzle flash at the nose, synced to the interceptor's shot cycle: a
  // star and jet with a white-hot core, a dark rim, sparks and smoke.
  let shot_phase = fract(t * 1.7);
  if (shot_phase < 0.24) {
    let f = 1.0 - shot_phase / 0.24;
    let o = player + vec2<f32>(0.0, -0.030);
    let jet = sd_segment(p, o, o + vec2<f32>(sin(t * 40.0) * 0.002, -0.060 * f));
    let star = min(jet, abs(length(p - o) - 0.018 * f) - 0.0022);
    let core = 1.0 - smoothstep(0.0, 0.0026, max(star, 0.0));
    let hot = 1.0 - smoothstep(0.0, 0.0072, max(star, 0.0));
    let rim = (1.0 - smoothstep(0.0, 0.0115, max(star, 0.0))) - hot;
    rgb *= 1.0 - rim * 0.45 * f;
    rgb += (vec3<f32>(1.0, 0.95, 0.75) * hot * 1.0 + vec3<f32>(1.0) * core * 1.5) * f;
    for (var i = 0u; i < 3u; i = i + 1u) {
      let fi = f32(i);
      let sa = 1.6 + fi * 0.9 + hash11(fi + floor(t * 1.7)) * 0.8;
      let sp = o + vec2<f32>(cos(sa), sin(sa)) * (0.01 + f * 0.02);
      rgb += vec3<f32>(1.0, 0.75, 0.30) * (1.0 - smoothstep(0.0, 0.0022, length(p - sp))) * f;
    }
    rgb += vec3<f32>(0.30, 0.26, 0.40)
      * (1.0 - smoothstep(0.0, 0.012, length(p - o - vec2<f32>(0.0, 0.03 + (1.0 - f) * 0.03))))
      * f * 0.20;
  }

  // Hex-cell dome shield around the interceptor.
  let shield_r = 0.075 + treble * 0.008 + kick * 0.010;
  rgb += shield_dome(p, player, shield_r, t, 0.35 + treble * 0.5 + kick * 0.4);

  // Audio-driven special weapons: lance, side lasers, petals, nova.
  rgb += player_weapons(p, player, t, bass, mid, treble, kick) * glow;

  // Thruster, engine sparks and hitbox pip.
  let thrust = 0.030 + bass * 0.016 + kick * 0.020;
  rgb += flame(p, player + vec2<f32>(0.0, 0.042), thrust, 0.010, t) * glow;
  for (var i = 0u; i < 3u; i = i + 1u) {
    let fi = f32(i);
    let age = fract(t * 2.0 + fi * 0.33);
    let spark = player + vec2<f32>((fi - 1.0) * 0.012 + sin(t * 8.0 + fi) * 0.004, 0.05 + age * 0.06);
    rgb += vec3<f32>(1.0, 0.6, 0.2) * (1.0 - smoothstep(0.0, 0.004, length(p - spark))) * (1.0 - age) * 0.8;
  }
  rgb += vec3<f32>(1.0, 0.6, 0.75) * (1.0 - smoothstep(0.0, 0.0028, length(p - player - vec2<f32>(0.0, 0.006)))) * 0.9;

  // ---- bullets -------------------------------------------------------------
  var bullets = vec3<f32>(0.0);
  // Dark ink under the bullet rims, applied to the scene before the glow.
  var ink = 0.0;

  // Ring burst from slot 0 while it lives.
  let ring_phase = fract(t * 0.50);
  let ring_count = floor(44.0 * (0.35 + density * 0.65));
  for (var i = 0u; i < 44u; i = i + 1u) {
    let fi = f32(i);
    let vis = clamp(ring_count - fi, 0.0, 1.0) * flyers[0].alive;
    if (vis > 0.0) {
      let a = fi * TAU / 44.0 + t * 0.55;
      let dir = vec2<f32>(cos(a), sin(a));
      let radius = ring_phase * (0.48 + bass * 0.12);
      let kind = select(1u, 4u, i % 3u == 0u);
      let hit = bullet_hit(p, Bullet(enemy_a + dir * radius, dir, 0.0130, kind, HOT_PINK, vis, t * 0.8 + fi));
      bullets += hit.rgb;
      ink = max(ink, hit.a);
    }
  }

  // Boss flower: alternating petals and stars in two counter-rotating
  // layers, opening from the eye.
  let flower_phase = fract(t * 0.30 + 0.15);
  let flower_count = floor(40.0 * (0.35 + density * 0.65));
  for (var i = 0u; i < 40u; i = i + 1u) {
    let fi = f32(i);
    let vis = clamp(flower_count - fi, 0.0, 1.0) * boss_state.alive;
    if (vis > 0.0) {
      let spin = select(-1.0, 1.0, i % 2u == 0u);
      let a = fi * TAU / 40.0 + spin * t * 0.5;
      let dir = vec2<f32>(cos(a), sin(a));
      let radius = 0.10 + flower_phase * (0.42 + bass * 0.10);
      let kind = select(4u, 5u, i % 2u == 0u);
      let kind2 = select(kind, 11u, i % 5u == 2u);
      let colour = mix(HOT_PINK, GOLD, fi / 39.0);
      let hit = bullet_hit(p, Bullet(boss + dir * radius, dir, 0.0095, kind2, colour, vis, spin * t * 1.5));
      bullets += hit.rgb;
      ink = max(ink, hit.a);
    }
  }

  // Cyan spiral from slot 1 while it lives. Slow on purpose: the stream
  // reads as a drifting helix, and the mid band only nudges the rotation.
  let spiral_count = floor(30.0 * (0.30 + density * 0.70));
  for (var i = 0u; i < 30u; i = i + 1u) {
    let fi = f32(i);
    let vis = clamp(spiral_count - fi, 0.0, 1.0) * flyers[1].alive;
    if (vis > 0.0) {
      let age = fract(t * 0.22 + fi * 0.6180339);
      let a = fi * 2.399963 + t * (0.55 + mid * 0.18);
      let dir = vec2<f32>(cos(a), sin(a));
      let kind = select(select(0u, 10u, i % 4u == 0u), 13u, i % 9u == 0u);
      let hit = bullet_hit(
        p,
        Bullet(
          enemy_b + dir * age * 0.62,
          dir,
          0.0095,
          kind,
          CYAN,
          vis * (1.0 - age * 0.15),
          t * 1.2 + fi,
        ),
      );
      bullets += hit.rgb;
      ink = max(ink, hit.a);
    }
  }

  // Aimed needle fan from the boss eye.
  let aim = normalize(player - boss);
  let aim_angle = atan2(aim.y, aim.x);
  let fan_count = floor(12.0 * (0.40 + density * 0.60));
  for (var i = 0u; i < 12u; i = i + 1u) {
    let fi = f32(i);
    let vis = clamp(fan_count - fi, 0.0, 1.0) * boss_state.alive;
    if (vis > 0.0) {
      let a = aim_angle + (fi - 5.5) * 0.10 + sin(t * 0.9) * 0.15;
      let dir = vec2<f32>(cos(a), sin(a));
      let age = fract(t * 0.65 + fi * 0.0833);
      let kind = select(9u, 1u, i % 2u == 0u);
      let hit = bullet_hit(p, Bullet(boss + dir * age * 0.75, dir, 0.0095, kind, GOLD, vis, 0.0));
      bullets += hit.rgb;
      ink = max(ink, hit.a);
      // Impact where the round lands at the end of its flight.
      let land = smoothstep(0.78, 1.0, age);
      if (land > 0.01) {
        bullets += impact(p, boss + dir * 0.75, a, land, GOLD);
      }
    }
  }

  // Violet curtain drifting down the whole field at world-scroll speed.
  let curtain_count = floor(24.0 * (0.30 + density * 0.70));
  for (var i = 0u; i < 24u; i = i + 1u) {
    let fi = f32(i);
    let vis = clamp(curtain_count - fi, 0.0, 1.0);
    if (vis > 0.0) {
      let x = -0.85 + 1.70 * fi / 23.0 + sin(t * 0.6 + fi) * 0.02;
      let y = fract(t * 0.16 + hash11(fi * 5.13));
      let kind = select(3u, 9u, i % 3u == 0u);
      let hit = bullet_hit(p, Bullet(vec2<f32>(x, y), vec2<f32>(0.0, 1.0), 0.0120, kind, VIOLET, vis, t * 0.7 + fi));
      bullets += hit.rgb;
      ink = max(ink, hit.a);
    }
  }

  // Side sweepers crossing the field from both edges.
  let sweep_count = floor(20.0 * (0.30 + density * 0.70));
  for (var i = 0u; i < 20u; i = i + 1u) {
    let fi = f32(i);
    let vis = clamp(sweep_count - fi, 0.0, 1.0);
    if (vis > 0.0) {
      let side = select(-1.0, 1.0, i % 2u == 0u);
      let age = fract(t * 0.22 + fi * 0.049);
      let pos = vec2<f32>(
        side * (0.95 - age * 1.9),
        0.14 + hash11(fi * 3.7) * 0.55 + sin(age * 5.0 + fi) * 0.04,
      );
      let dir = vec2<f32>(-side, 0.0);
      let kind = select(12u, 6u, i % 3u == 0u);
      let hit = bullet_hit(
        p,
        Bullet(pos, dir, 0.0090, kind, mix(CYAN, VIOLET, hash11(fi)), vis, t * 1.3 + fi),
      );
      bullets += hit.rgb;
      ink = max(ink, hit.a);
    }
  }

  // The interceptor's own MINT needles; the treble widens the stream.
  let shot_count = floor(4.0 + treble * 8.0);
  for (var i = 0u; i < 12u; i = i + 1u) {
    let fi = f32(i);
    if (fi < shot_count) {
      let age = fract(t * 1.7 + fi * 0.13);
      let spread = (fi - (shot_count - 1.0) * 0.5) * 0.024;
      let pos = player + vec2<f32>(spread + sin(age * 6.0 + fi) * 0.004, -age * 0.80);
      let hit = bullet_hit(
        p,
        Bullet(pos, vec2<f32>(0.0, -1.0), 0.0070, select(2u, 13u, i % 4u == 0u), MINT, 1.2 - age * 0.5, t * 2.0 + fi),
      );
      bullets += hit.rgb;
      ink = max(ink, hit.a);
    }
  }

  // Kick shockwave from the boss, only while it is in play.
  let shock_phase = fract(t * 0.70);
  let shock = 1.0 - smoothstep(0.0, 0.014, abs(length(p - boss) - shock_phase * 0.65));
  bullets += vec3<f32>(1.0, 0.5, 0.2) * shock * (0.18 + kick * 1.3) * (1.0 - shock_phase) * boss_state.alive;

  rgb *= 1.0 - ink * 0.45;
  rgb += bullets * glow;

  // ---- sweeping crimson lasers --------------------------------------------
  for (var i = 0u; i < 2u; i = i + 1u) {
    let fi = f32(i);
    let x = sin(t * 0.45 + fi * 2.6) * 0.70;
    let head = fract(t * 0.20 + fi * 0.5);
    let d = sd_segment(p, vec2<f32>(x, head - 0.38), vec2<f32>(x, head)) - 0.004;
    let core = 1.0 - smoothstep(0.0, 0.003, max(d, 0.0));
    let halo = max(0.0, 1.0 - abs(d) / 0.030);
    rgb += CRIMSON * (core * 1.2 + halo * halo * 0.4) * (0.55 + treble * 0.65) * glow;
  }

  // ---- muzzle flashes (live emitters only) ---------------------------------
  let muzzle = 0.5 + 0.5 * kick;
  rgb += HOT_PINK * exp(-length(p - enemy_a) * 46.0) * 0.5 * muzzle * flyers[0].alive;
  rgb += CYAN * exp(-length(p - enemy_b) * 46.0) * 0.5 * muzzle * flyers[1].alive;
  rgb += GOLD * exp(-length(p - boss) * 34.0) * 0.55 * (0.5 + 0.5 * sin(t * 2.0)) * boss_state.alive;

  // ---- HUD (unshaken, unzoomed) --------------------------------------------
  let hud = vec2<f32>((uv.x - 0.5) * aspect, uv.y);
  let bar_y = 0.055;
  let bar_half = 0.30;
  // The bar is the encounter: drains under fire, empty while the boss is
  // dead, refills when the next cycle warps in.
  let health = clamp(boss_state.health, 0.0, 1.0);
  let frame_d = sd_box(vec2<f32>(hud.x, hud.y - bar_y), vec2<f32>(bar_half, 0.007));
  rgb += vec3<f32>(0.90, 0.85, 1.0) * (1.0 - smoothstep(0.0, 0.0018, abs(frame_d) - 0.0012)) * 0.55;
  let fill_centre = -bar_half + bar_half * health;
  let fill_d = sd_box(vec2<f32>(hud.x - fill_centre, hud.y - bar_y), vec2<f32>(bar_half * health, 0.0045));
  rgb += mix(vec3<f32>(1.0, 0.15, 0.35), vec3<f32>(1.0, 0.75, 0.2), health)
    * (1.0 - smoothstep(0.0, 0.0015, max(fill_d, 0.0))) * 0.9;
  rgb += vec3<f32>(1.0, 0.35, 0.5) * (1.0 - smoothstep(0.0, 0.0015, sd_rhombus(hud - vec2<f32>(-bar_half - 0.012, bar_y), 0.010)));
  rgb += vec3<f32>(1.0, 0.35, 0.5) * (1.0 - smoothstep(0.0, 0.0015, sd_rhombus(hud - vec2<f32>(bar_half + 0.012, bar_y), 0.010)));

  // Lives (bottom left) and power meter (bottom right).
  for (var i = 0u; i < 3u; i = i + 1u) {
    let fi = f32(i);
    let blink = 0.55 + 0.45 * sin(t * 3.0 + fi * 1.7);
    rgb += vec3<f32>(1.0, 0.25, 0.45)
      * (1.0 - smoothstep(0.0, 0.0015, sd_rhombus(hud - vec2<f32>(-0.82 + fi * 0.030, 0.945), 0.008)))
      * blink;
  }
  for (var i = 0u; i < 5u; i = i + 1u) {
    let fi = f32(i);
    let lit = clamp(treble * 6.0 - fi, 0.0, 1.0);
    let d = sd_box(hud - vec2<f32>(0.72 + fi * 0.022, 0.940), vec2<f32>(0.006, 0.016));
    rgb += mix(vec3<f32>(0.15, 0.25, 0.40), vec3<f32>(0.30, 1.00, 0.90), lit)
      * (1.0 - smoothstep(0.0, 0.0015, d)) * (0.25 + lit * 0.75);
  }

  // ---- grade ---------------------------------------------------------------
  rgb += vec3<f32>(0.25, 0.08, 0.18) * kick * 0.12;
  var col = vec3<f32>(1.0) - exp(-rgb * 1.6);

  let hue = props.u_hue.x;
  if (hue > 0.001) {
    let shifted = vec3<f32>(fract(hue + dot(col, vec3<f32>(0.299, 0.587, 0.114)) * 0.0), 1.0, 1.0);
    let k = shifted.x;
    let r = clamp(abs(k * 6.0 - 3.0) - 1.0, 0.0, 1.0);
    let g = clamp(2.0 - abs(k * 6.0 - 2.0), 0.0, 1.0);
    let b = clamp(2.0 - abs(k * 6.0 - 4.0), 0.0, 1.0);
    let tint = vec3<f32>(r, g, b);
    col = mix(col, col * tint + tint * 0.08, 0.45);
  }

  col *= 0.95 + 0.05 * sin(uv.y * 480.0);
  let vig = 1.0 - smoothstep(0.35, 0.95, length((uv - 0.5) * vec2<f32>(1.15, 1.0)));
  col *= 0.50 + 0.50 * vig;
  col += (hash21(uv * res + fract(t)) - 0.5) * 0.012;

  return vec4<f32>(max(col, vec3<f32>(0.0)), 1.0);
}
"#;

pub(crate) fn module() -> ShaderModule {
    let props = vec![
        ShaderProp {
            name: "u_speed".into(),
            kind: PropKind::Float,
            label: "Speed".into(),
            min: 0.1,
            max: 4.0,
            step: 0.01,
            default: 1.0,
        },
        ShaderProp {
            name: "u_density".into(),
            kind: PropKind::Float,
            label: "Bullet Density".into(),
            min: 0.05,
            max: 1.0,
            step: 0.01,
            default: 0.85,
        },
        ShaderProp {
            name: "u_glow".into(),
            kind: PropKind::Float,
            label: "Glow".into(),
            min: 0.0,
            max: 2.0,
            step: 0.01,
            default: 1.0,
        },
        ShaderProp {
            name: "u_hue".into(),
            kind: PropKind::Float,
            label: "Hue Shift".into(),
            min: 0.0,
            max: 1.0,
            step: 0.01,
            default: 0.0,
        },
        ShaderProp {
            name: "u_audio".into(),
            kind: PropKind::Float,
            label: "Audio Response".into(),
            min: 0.0,
            max: 2.0,
            step: 0.01,
            default: 1.0,
        },
        ShaderProp {
            name: "u_zoom".into(),
            kind: PropKind::Float,
            label: "Zoom".into(),
            min: 0.6,
            max: 1.6,
            step: 0.01,
            default: 1.0,
        },
    ];
    ShaderModule {
        name: "Bullet Hell".into(),
        fragment_wgsl: direct_fragment(&fragment_with_props(BODY, &props)),
        meta_author: "VmodV".into(),
        meta_version: "1.0.0".into(),
        category: Some("2d-scenes".into()),
        audio: true,
        audio_features: &["bass", "mid", "treble"],
        preview_with_output: true,
        props,
    }
}
