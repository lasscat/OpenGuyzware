use super::*;
use crate::save::{OreimoDocumentKind, SaveSnapshot};
use ogw_gfx::{ColorFilterKind, TransitionKind};
use ogw_motionportrait::MpEmotionLevel;
use ogw_vfs::MultiDiscMount;

mod gen3;
mod subsystems;

use crate::save::SaveManager;
use ogw_audio::{build_synthetic_adx, build_synthetic_afs2};
use ogw_script::build_synthetic_obj;
use ogw_vfs::{build_synthetic_gpda, crc32_mpeg2};

pub(super) fn utf16_prefixed(s: &str) -> Vec<u8> {
    let units: Vec<u16> = s.encode_utf16().collect();
    let mut out = Vec::with_capacity(4 + units.len() * 2);
    out.extend_from_slice(&(units.len() as u32).to_le_bytes());
    for u in units {
        out.extend_from_slice(&u.to_le_bytes());
    }
    out
}

pub(super) fn build_synthetic_gim(width: u16, height: u16) -> Vec<u8> {
    let pixel_bytes = usize::from(width) * usize::from(height) * 4;
    let img_data_len = 0x40 + pixel_bytes;
    let img_chunk_size = 16 + img_data_len;
    let pic_chunk_size = 16 + img_chunk_size;
    let root_chunk_size = 16 + pic_chunk_size;

    let mut out = Vec::with_capacity(16 + root_chunk_size);
    out.extend_from_slice(b"MIG.00.1PSP\0\0\0\0\0");

    let push_chunk = |buf: &mut Vec<u8>, ctype: u16, next: u32, child: u32, data: u32| {
        buf.extend_from_slice(&ctype.to_le_bytes());
        buf.extend_from_slice(&0u16.to_le_bytes());
        buf.extend_from_slice(&next.to_le_bytes());
        buf.extend_from_slice(&child.to_le_bytes());
        buf.extend_from_slice(&data.to_le_bytes());
    };

    push_chunk(&mut out, 0x0002, root_chunk_size as u32, 16, 16);
    push_chunk(&mut out, 0x0003, pic_chunk_size as u32, 16, 16);
    push_chunk(
        &mut out,
        0x0004,
        img_chunk_size as u32,
        img_chunk_size as u32,
        16,
    );

    let mut hdr = [0u8; 0x40];
    hdr[0x00..0x02].copy_from_slice(&48u16.to_le_bytes());
    hdr[0x04..0x06].copy_from_slice(&3u16.to_le_bytes()); // RGBA8888
    hdr[0x06..0x08].copy_from_slice(&0u16.to_le_bytes()); // Linear
    hdr[0x08..0x0A].copy_from_slice(&width.to_le_bytes());
    hdr[0x0A..0x0C].copy_from_slice(&height.to_le_bytes());
    hdr[0x0C..0x0E].copy_from_slice(&32u16.to_le_bytes());
    hdr[0x0E..0x10].copy_from_slice(&4u16.to_le_bytes());
    hdr[0x10..0x12].copy_from_slice(&1u16.to_le_bytes());
    hdr[0x12..0x14].copy_from_slice(&2u16.to_le_bytes());
    hdr[0x18..0x1C].copy_from_slice(&0x30u32.to_le_bytes());
    hdr[0x1C..0x20].copy_from_slice(&0x40u32.to_le_bytes());
    hdr[0x20..0x24].copy_from_slice(&(pixel_bytes as u32).to_le_bytes());
    hdr[0x2A..0x2C].copy_from_slice(&1u16.to_le_bytes());
    hdr[0x2E..0x30].copy_from_slice(&1u16.to_le_bytes());
    hdr[0x30..0x34].copy_from_slice(&0x40u32.to_le_bytes());
    out.extend_from_slice(&hdr);

    for _ in 0..(usize::from(width) * usize::from(height)) {
        out.extend_from_slice(&[64, 128, 220, 255]);
    }
    out
}

#[test]
fn drives_synthetic_scene_with_layers_portraits_lipsync_audio_choices_and_saves() {
    let unique = format!(
        "ogw_scene_runtime_test_{}_{}",
        std::process::id(),
        SaveSnapshot::now_unix()
    );
    let root = std::env::temp_dir().join(&unique);
    let save_dir = std::env::temp_dir().join(format!("{unique}_saves"));
    std::fs::create_dir_all(root.join("PSP_GAME/USRDIR")).unwrap();
    std::fs::create_dir_all(root.join("PSP_GAME/INSDIR")).unwrap();
    std::fs::write(
        root.join("UMD_DATA.BIN"),
        b"NPJH-50568|0000000000000000|0001|G             |",
    )
    .unwrap();

    // Build synthetic GIMs for BG0 and Portrait slot 0 (2-layer GPDA bundle)
    let bg_gim = build_synthetic_gim(16, 16);
    let chara_layer0 = build_synthetic_gim(8, 8);
    let chara_layer1 = build_synthetic_gim(8, 8);
    let chara_bundle =
        build_synthetic_gpda(&[("00.gim", &chara_layer0), ("01.gim", &chara_layer1)]);

    // Build synthetic CRI AWB banks wrapping ADX tracks
    let pcm = vec![1000i16; 128];
    let adx = build_synthetic_adx(
        &pcm,
        1,
        44100,
        Some(ogw_audio::LoopPoints {
            start_sample: 32,
            end_sample: 96,
        }),
        0,
    );
    let bgm_awb = build_synthetic_afs2(&[(0, &adx)], 32);
    let se_awb = build_synthetic_afs2(&[(0, &adx)], 32);
    let voice_awb = build_synthetic_afs2(&[(0, &adx)], 32);
    std::fs::write(root.join("PSP_GAME/USRDIR/bgm.awb"), &bgm_awb).unwrap();
    std::fs::write(root.join("PSP_GAME/USRDIR/se.awb"), &se_awb).unwrap();
    std::fs::write(root.join("PSP_GAME/USRDIR/voice.awb"), &voice_awb).unwrap();

    // Build script #0:
    // [0] BG_SET img=0 alpha=0->255 dur=500ms
    // [1] CHARA_POS slot=0 (240, 10)
    // [2] CHARA_SHOW slot=0 alpha=0->255 dur=500ms
    // [3] BGM_PLAY track=0 vol=80
    // [4] SE_PLAY id=0 vol=100
    // [5] MSG voice=0 spk=0 "桐乃「テスト《漢字：かんじ》」"
    // [6] CHOICE ("Go" -> @7, "End" -> @8)
    // [7] MOVIE "OP.pmf" skippable=true
    // [8] RETURN
    let mut bg_cmd = Vec::new();
    for w in [0i32, 0, 255, 500, 0, 100] {
        bg_cmd.extend_from_slice(&w.to_le_bytes());
    }
    let mut c_pos = Vec::new();
    c_pos.extend_from_slice(&0u16.to_le_bytes());
    c_pos.extend_from_slice(&240i16.to_le_bytes());
    c_pos.extend_from_slice(&10i16.to_le_bytes());
    let mut c_show = Vec::new();
    c_show.extend_from_slice(&0u16.to_le_bytes());
    c_show.extend_from_slice(&0u32.to_le_bytes());
    c_show.extend_from_slice(&255u32.to_le_bytes());
    c_show.extend_from_slice(&500u32.to_le_bytes());
    c_show.extend_from_slice(&1u32.to_le_bytes());
    let mut bgm_play = Vec::new();
    bgm_play.extend_from_slice(&0i32.to_le_bytes());
    bgm_play.extend_from_slice(&80i32.to_le_bytes());
    let mut se_play = Vec::new();
    se_play.extend_from_slice(&0i32.to_le_bytes());
    se_play.extend_from_slice(&100i32.to_le_bytes());
    let mut msg = vec![0u8];
    msg.extend_from_slice(&0i16.to_le_bytes());
    msg.extend_from_slice(&0i16.to_le_bytes());
    msg.extend_from_slice(&utf16_prefixed("桐乃「テスト《漢字：かんじ》」"));
    let mut choice = Vec::new();
    choice.extend_from_slice(&2u32.to_le_bytes());
    choice.extend_from_slice(&7u32.to_le_bytes());
    choice.extend_from_slice(&utf16_prefixed("Go"));
    choice.extend_from_slice(&0u32.to_le_bytes());
    choice.extend_from_slice(&8u32.to_le_bytes());
    choice.extend_from_slice(&utf16_prefixed("End"));
    choice.extend_from_slice(&0u32.to_le_bytes());
    let mut movie = utf16_prefixed("OP.pmf");
    movie.extend_from_slice(&1u32.to_le_bytes());

    let obj_bytes = build_synthetic_obj(
        "2012/01/01 00:00:00",
        &[
            (204, &bg_cmd),
            (501, &c_pos),
            (500, &c_show),
            (600, &bgm_play),
            (604, &se_play),
            (100, &msg),
            (103, &choice),
            (706, &movie),
            (705, &[0; 4]),
        ],
    );
    let vp_bytes = build_synthetic_gpda(&[("TEST_0000.wav.vol", b"1000,1110")]);

    // Pack into INSDIR/RES.DAT
    let mut archive = vec![0u8; 32768];
    archive[2048..2048 + bg_gim.len()].copy_from_slice(&bg_gim);
    archive[4096..4096 + chara_bundle.len()].copy_from_slice(&chara_bundle);
    archive[16384..16384 + obj_bytes.len()].copy_from_slice(&obj_bytes);
    archive[24576..24576 + vp_bytes.len()].copy_from_slice(&vp_bytes);
    std::fs::write(root.join("PSP_GAME/INSDIR/RES.DAT"), &archive).unwrap();

    let sm_text = format!(
        "res.dat 0 32768 0 0 3 \r\n\
         \timage_bg 2048 2048 0 0 1 \r\n\
         \t\tBG00A.gim 2048 {} {} \r\n\
         \timage_charactor 4096 12288 0 0 1 \r\n\
         \t\tKI_00.gim 4096 {} {} \r\n\
         \tscript 16384 16384 0 0 1 \r\n\
         \t\tAASTARTPOINT 16384 16384 0 0 1 \r\n\
         \t\t\t000 16384 16384 0 0 2 \r\n\
         \t\t\t\t000scriptAASTARTPOINT.obj.gz 16384 {} {} \r\n\
         \t\t\t\t001voicepack.gz 24576 {} {} \r\n",
        bg_gim.len(),
        crc32_mpeg2(&bg_gim),
        chara_bundle.len(),
        crc32_mpeg2(&chara_bundle),
        obj_bytes.len(),
        crc32_mpeg2(&obj_bytes),
        vp_bytes.len(),
        crc32_mpeg2(&vp_bytes),
    );
    let sm_gpda = build_synthetic_gpda(&[("res.map.gz", sm_text.as_bytes())]);
    let text_gpda = build_synthetic_gpda(&[
        ("scriptname.txt", b"AASTARTPOINT.txt\r\n"),
        ("selist.txt", b"SE000.hca\r\n"),
    ]);
    let mut z1 = Vec::new();
    z1.extend_from_slice(&1u32.to_le_bytes());
    z1.extend_from_slice(&9u32.to_le_bytes());
    let mut z2 = Vec::new();
    z2.extend_from_slice(&1u32.to_le_bytes());
    z2.extend_from_slice(&0u32.to_le_bytes());
    z2.extend_from_slice(&6u32.to_le_bytes());
    z2.extend_from_slice(&0u32.to_le_bytes());
    let mut z3 = Vec::new();
    z3.extend_from_slice(&1u32.to_le_bytes());
    z3.extend_from_slice(&0u32.to_le_bytes());
    z3.extend_from_slice(&5u32.to_le_bytes());
    let script_gpda = build_synthetic_gpda(&[("zz1.tmp", &z1), ("zz2.tmp", &z2), ("zz3.tmp", &z3)]);
    let first_dat = build_synthetic_gpda(&[
        ("seekmap", &sm_gpda),
        ("text", &text_gpda),
        ("script", &script_gpda),
    ]);
    std::fs::write(root.join("PSP_GAME/USRDIR/first.dat"), &first_dat).unwrap();

    let vfs = MountedVfs::open(&root).unwrap();
    let mut rt = SceneRuntime::open(vfs, None).unwrap();
    rt.set_verify_audio_headers(true);

    // Step frame 1: lands on Dialogue #5
    rt.update(0.1).unwrap();
    assert_eq!(*rt.block(), RuntimeBlock::Dialogue);
    assert_eq!(rt.state().stats.bg_resolved, 1);
    assert_eq!(rt.state().stats.portrait_resolved, 1);
    assert_eq!(rt.state().stats.bgm_headers_ok, 1);
    assert_eq!(rt.state().stats.se_headers_ok, 1);
    assert_eq!(rt.state().stats.voice_headers_ok, 1);
    assert_eq!(rt.state().stats.voicepack_entries_synced, 1);
    assert!(rt.state().stats.resolution_errors.is_empty());

    // Typewriter & fade interpolation + VoicePack lip-sync (step in <=0.1s frames per dt clamp)
    for _ in 0..3 {
        rt.update(0.1).unwrap();
    }
    assert!(rt.state().portraits.get(&0).unwrap().mouth_open > 0.5);
    assert!(rt.state().layers.get(&LayerSlot::Background).unwrap().alpha > 0.4);

    // First advance finishes typewriter, second advances to Choice #6
    rt.advance().unwrap();
    if *rt.block() == RuntimeBlock::Dialogue {
        rt.advance().unwrap();
    }
    assert_eq!(*rt.block(), RuntimeBlock::Choice);

    // Save snapshot at Choice, reload via SaveManager, and verify round-trip
    let mgr = SaveManager::new(&save_dir);
    let snap = rt.save_snapshot();
    mgr.save_slot(0, &snap).unwrap();
    let loaded = mgr.load_slot(0).unwrap();
    assert_eq!(loaded.vm_state, snap.vm_state);
    rt.restore_snapshot(loaded).unwrap();
    assert_eq!(*rt.block(), RuntimeBlock::Choice);

    // Choose option 0 -> Movie "OP.pmf"
    rt.choose(0).unwrap();
    assert_eq!(*rt.block(), RuntimeBlock::Movie);
    assert_eq!(rt.state().movie.as_ref().unwrap().filename, "OP.pmf");

    // Advance during the startup grace window must not skip the movie accidentally.
    rt.advance().unwrap();
    assert_eq!(*rt.block(), RuntimeBlock::Movie);
    for _ in 0..5 {
        rt.update(0.1).unwrap();
    }
    rt.advance().unwrap();
    assert_eq!(*rt.block(), RuntimeBlock::Movie);

    // Once past movie_skip_grace_secs (0.85s), manual advance skips cleanly -> Halted.
    for _ in 0..5 {
        rt.update(0.1).unwrap();
    }
    rt.advance().unwrap();
    assert_eq!(*rt.block(), RuntimeBlock::Halted);

    // Standalone launch resets movie_elapsed_secs and programmatic skip_movie() remains immediate.
    rt.launch_standalone_movie("OP.pmf".to_string());
    assert_eq!(*rt.block(), RuntimeBlock::Movie);
    assert_eq!(rt.movie_elapsed_secs, 0.0);
    rt.advance().unwrap();
    assert_eq!(*rt.block(), RuntimeBlock::Movie);
    rt.skip_movie().unwrap();
    assert_eq!(*rt.block(), RuntimeBlock::Halted);

    let _ = std::fs::remove_dir_all(&root);
    let _ = std::fs::remove_dir_all(&save_dir);
}

#[test]
fn drives_synthetic_op1500_live2d_scene_with_motion_lipsync_and_save_restore() {
    let unique = format!(
        "ogw_live2d_scene_test_{}_{}",
        std::process::id(),
        SaveSnapshot::now_unix()
    );
    let root = std::env::temp_dir().join(&unique);
    let save_dir = std::env::temp_dir().join(format!("{unique}_saves"));
    std::fs::create_dir_all(root.join("PSP_GAME/USRDIR")).unwrap();
    std::fs::create_dir_all(root.join("PSP_GAME/INSDIR")).unwrap();
    std::fs::write(
        root.join("UMD_DATA.BIN"),
        b"NPJH-50569|0000000000000000|0002|G             |",
    )
    .unwrap();
    let bgm_awb = build_synthetic_afs2(&[(0, b"HCA\0")], 32);
    std::fs::write(root.join("PSP_GAME/USRDIR/bgm.awb"), &bgm_awb).unwrap();

    let moc_bytes = ogw_live2d::build_synthetic_moc(1280, 1380, ogw_live2d::BlendMode::Alpha);
    let mtn_bytes = b"# Live2D Animator Motion Data\r\n$fps=30\r\nPARAM_ANGLE_X=0,10,20,30\r\nPARAM_ANGLE_Z=0,5,10,15\r\n";
    let tex_gim = build_synthetic_gim(16, 16);

    let build_l2d_cmd = |sub: u32, slot: u32, words: &[u32]| -> Vec<u8> {
        let mut v = Vec::new();
        v.extend_from_slice(&sub.to_le_bytes());
        v.extend_from_slice(&slot.to_le_bytes());
        for &w in words {
            v.extend_from_slice(&w.to_le_bytes());
        }
        v
    };

    let load_cmd = build_l2d_cmd(2, 1, &[0, 1, 1, 0]);
    let pivot_cmd = build_l2d_cmd(14, 0, &[640.0f32.to_bits(), 690.0f32.to_bits()]);
    let scale_cmd = build_l2d_cmd(13, 0, &[0.32f32.to_bits(), 0.32f32.to_bits(), 0]);
    let pos_cmd = build_l2d_cmd(12, 0, &[240.0f32.to_bits(), 100.0f32.to_bits(), 0]);
    let idle_cmd = build_l2d_cmd(16, 0, &[0]);
    let expr_cmd = build_l2d_cmd(6, 0, &[1, 1.0f32.to_bits()]);
    let tint_cmd = build_l2d_cmd(21, 0, &[255, 200, 220, 255]);
    let show_cmd = build_l2d_cmd(3, 0, &[1]);
    let mut msg = vec![0u8];
    msg.extend_from_slice(&0i16.to_le_bytes());
    msg.extend_from_slice(&200i16.to_le_bytes()); // Oreimo 2 D2 speaker 200 -> Live2D slot 0
    msg.extend_from_slice(&utf16_prefixed("桐乃「Live2Dテスト！」"));

    let obj_bytes = build_synthetic_obj(
        "2012/05/17 00:00:00",
        &[
            (1500, &load_cmd),
            (1500, &pivot_cmd),
            (1500, &scale_cmd),
            (1500, &pos_cmd),
            (1500, &idle_cmd),
            (1500, &expr_cmd),
            (1500, &tint_cmd),
            (1500, &show_cmd),
            (100, &msg),
            (705, &[0; 4]),
        ],
    );
    let vp_bytes = build_synthetic_gpda(&[("L2D_0000.wav.vol", b"1000,1111")]);

    let mut archive = vec![0u8; 65536];
    archive[2048..2048 + moc_bytes.len()].copy_from_slice(&moc_bytes);
    archive[8192..8192 + mtn_bytes.len()].copy_from_slice(mtn_bytes);
    archive[12288..12288 + tex_gim.len()].copy_from_slice(&tex_gim);
    archive[16384..16384 + obj_bytes.len()].copy_from_slice(&obj_bytes);
    archive[24576..24576 + vp_bytes.len()].copy_from_slice(&vp_bytes);
    std::fs::write(root.join("PSP_GAME/INSDIR/RES.DAT"), &archive).unwrap();

    let sm_text = format!(
        "res.dat 0 65536 0 0 2 \r\n\
         \tlive2d 2048 14336 0 0 3 \r\n\
         \t\tlive2d_model 2048 6144 0 0 1 \r\n\
         \t\t\ttest.moc 2048 {} {} \r\n\
         \t\tlive2d_motion 8192 4096 0 0 1 \r\n\
         \t\t\tidle.mtn 8192 {} {} \r\n\
         \t\tlive2d_texture 12288 4096 0 0 1 \r\n\
         \t\t\ttex0.gim 12288 {} {} \r\n\
         \tscript 16384 16384 0 0 1 \r\n\
         \t\tAASTARTPOINT 16384 16384 0 0 1 \r\n\
         \t\t\t000 16384 16384 0 0 2 \r\n\
         \t\t\t\t000scriptAASTARTPOINT.obj.gz 16384 {} {} \r\n\
         \t\t\t\t001voicepack.gz 24576 {} {} \r\n",
        moc_bytes.len(),
        crc32_mpeg2(&moc_bytes),
        mtn_bytes.len(),
        crc32_mpeg2(mtn_bytes),
        tex_gim.len(),
        crc32_mpeg2(&tex_gim),
        obj_bytes.len(),
        crc32_mpeg2(&obj_bytes),
        vp_bytes.len(),
        crc32_mpeg2(&vp_bytes),
    );
    let sm_gpda = build_synthetic_gpda(&[("res.map.gz", sm_text.as_bytes())]);
    let text_gpda = build_synthetic_gpda(&[("scriptname.txt", b"AASTARTPOINT.txt\r\n")]);
    let mut z1 = Vec::new();
    z1.extend_from_slice(&1u32.to_le_bytes());
    z1.extend_from_slice(&10u32.to_le_bytes());
    let mut z2 = Vec::new();
    z2.extend_from_slice(&0u32.to_le_bytes());
    let mut z3 = Vec::new();
    z3.extend_from_slice(&1u32.to_le_bytes());
    z3.extend_from_slice(&0u32.to_le_bytes());
    z3.extend_from_slice(&8u32.to_le_bytes());
    let script_gpda = build_synthetic_gpda(&[("zz1.tmp", &z1), ("zz2.tmp", &z2), ("zz3.tmp", &z3)]);
    let first_dat = build_synthetic_gpda(&[
        ("seekmap", &sm_gpda),
        ("text", &text_gpda),
        ("script", &script_gpda),
    ]);
    std::fs::write(root.join("PSP_GAME/USRDIR/first.dat"), &first_dat).unwrap();

    let vfs = MountedVfs::open(&root).unwrap();
    let mut rt = SceneRuntime::open(vfs, None).unwrap();
    rt.set_verify_audio_headers(true);

    rt.update(0.1).unwrap();
    assert_eq!(*rt.block(), RuntimeBlock::Dialogue);
    assert_eq!(rt.state().stats.live2d_models_loaded, 1);
    assert_eq!(rt.state().stats.live2d_motions_loaded, 1);
    assert_eq!(rt.state().stats.live2d_textures_loaded, 1);
    assert_eq!(rt.state().stats.live2d_commands_handled, 8);
    assert!(rt.state().stats.resolution_errors.is_empty());

    rt.update(0.1).unwrap();
    assert!(rt.state().stats.live2d_meshes_evaluated >= 2);
    let actor = rt.state().live2d_portraits.get(&0).unwrap();
    assert!(actor.visible);
    assert!(actor.instance.mouth_open() > 0.5);
    assert!((actor.tint[1] - 200.0 / 255.0).abs() < 1e-3);

    // Verify SaveManager JSON snapshot persists & restores Live2D actor cleanly
    let mgr = SaveManager::new(&save_dir);
    let snap = rt.save_snapshot();
    assert_eq!(snap.live2d_portraits.len(), 1);
    mgr.save_slot(0, &snap).unwrap();
    let loaded = mgr.load_slot(0).unwrap();
    assert_eq!(loaded, snap);
    rt.restore_snapshot(loaded).unwrap();
    assert!(rt.state().live2d_portraits.contains_key(&0));
    assert!(rt.state().live2d_portraits.get(&0).unwrap().visible);

    let _ = std::fs::remove_dir_all(&root);
    let _ = std::fs::remove_dir_all(&save_dir);
}

#[test]
fn drives_synthetic_op8xx_motionportrait_scene_with_lipsync_and_save_restore() {
    let unique = format!(
        "ogw_mp_scene_test_{}_{}",
        std::process::id(),
        SaveSnapshot::now_unix()
    );
    let root = std::env::temp_dir().join(&unique);
    let save_dir = std::env::temp_dir().join(format!("{unique}_saves"));
    std::fs::create_dir_all(root.join("PSP_GAME/USRDIR")).unwrap();
    std::fs::write(
        root.join("UMD_DATA.BIN"),
        b"ULJS-00186|0000000000000000|0001|G             |",
    )
    .unwrap();

    let face_dat = ogw_motionportrait::build_synthetic_itom();
    let zmap_dat = ogw_motionportrait::build_synthetic_zmap();
    let cl_dat = b"backhair.gim,,,,\r\nbody01.gim,,,,\r\n,,,,\r\n,,,,\r\nmayu01s.gim,,,,\r\n,,,,\r\nmayu01.gim,,,,\r\nkuti011.gim,kuti012.gim,kuti013.gim,,\r\nhoho.gim,,,,\r\n";
    let face_gim = build_synthetic_gim(16, 16);
    let kuti_gim = build_synthetic_gim(8, 8);

    let pack_i32 =
        |vals: &[i32]| -> Vec<u8> { vals.iter().flat_map(|v| v.to_le_bytes()).collect() };
    let pack_i16 =
        |vals: &[i16]| -> Vec<u8> { vals.iter().flat_map(|v| v.to_le_bytes()).collect() };
    let pack_f32_i32 = |fs: &[f32], is: &[i32]| -> Vec<u8> {
        let mut v: Vec<u8> = fs.iter().flat_map(|x| x.to_le_bytes()).collect();
        v.extend(is.iter().flat_map(|x| x.to_le_bytes()));
        v
    };

    let op816 = pack_i32(&[1500, 3500, 35]);
    let op815 = pack_f32_i32(&[0.8, 0.5, 2.0], &[]);
    let op821 = pack_f32_i32(&[0.01, 0.01], &[]);
    let op800 = pack_i16(&[16, 6, 0, 40, 0, -88, -1, 400, 0, 400]);
    let op807 = pack_i32(&[0]);
    let op822 = pack_i32(&[255]);
    let op820 = pack_i32(&[0]);
    let op813 = pack_f32_i32(&[-1.5, 1.0, 2.0], &[200, 1]);
    let op811 = pack_f32_i32(&[0.02, -0.01, 0.02, -0.01], &[200, 1]);
    let op805 = pack_i32(&[0]);
    // Gen 1.1 OP 100 dialogue: i16 voice_id, i16 speaker_id, utf16_prefixed
    let mut msg = Vec::new();
    msg.extend_from_slice(&0i16.to_le_bytes());
    msg.extend_from_slice(&1i16.to_le_bytes());
    msg.extend_from_slice(&utf16_prefixed("大河「モーションポートレートテスト！」"));

    let obj_bytes = build_synthetic_obj(
        "2009/03/23 00:00:00",
        &[
            (816, &op816),
            (815, &op815),
            (821, &op821),
            (800, &op800),
            (807, &op807),
            (822, &op822),
            (820, &op820),
            (813, &op813),
            (811, &op811),
            (805, &op805),
            (100, &msg),
            (705, &[0; 4]),
        ],
    );
    let vp_bytes = build_synthetic_gpda(&[("", b"1000,1111")]);

    let mut archive = vec![0u8; 98304];
    archive[2048..2048 + obj_bytes.len()].copy_from_slice(&obj_bytes);
    archive[8192..8192 + vp_bytes.len()].copy_from_slice(&vp_bytes);
    archive[16384..16384 + face_dat.len()].copy_from_slice(&face_dat);
    archive[36864..36864 + zmap_dat.len()].copy_from_slice(&zmap_dat);
    archive[53248..53248 + cl_dat.len()].copy_from_slice(cl_dat);
    archive[57344..57344 + face_gim.len()].copy_from_slice(&face_gim);
    archive[61440..61440 + kuti_gim.len()].copy_from_slice(&kuti_gim);
    std::fs::write(root.join("PSP_GAME/USRDIR/resource.dat"), &archive).unwrap();

    let sm_text = format!(
        "resource.dat 0 98304 0 0 1 \r\n\
         \tscript.dat 2048 96256 0 0 1 \r\n\
         \t\t_MP_TIG1.dat 2048 96256 0 0 1 \r\n\
         \t\t\t_MP_TIG1.dat 2048 96256 0 0 3 \r\n\
         \t\t\t\t_MP_TIG1.obj.gz 2048 {} {} \r\n\
         \t\t\t\t_MP_TIG1.dat.gz 8192 {} {} \r\n\
         \t\t\t\t_MP_TIG1.dat 16384 65536 0 0 1 \r\n\
         \t\t\t\t\tMP_TAIGA03.dat 16384 65536 0 0 5 \r\n\
         \t\t\t\t\t\tface.dat 16384 {} {} \r\n\
         \t\t\t\t\t\tzmap.dat 36864 {} {} \r\n\
         \t\t\t\t\t\tchangelist.dat 53248 {} {} \r\n\
         \t\t\t\t\t\tbase.dat 57344 4096 0 0 1 \r\n\
         \t\t\t\t\t\t\tface.gim.gz 57344 {} {} \r\n\
         \t\t\t\t\t\tlayer.dat 61440 4096 0 0 1 \r\n\
         \t\t\t\t\t\t\tkuti013.gim.gz 61440 {} {} \r\n",
        obj_bytes.len(),
        crc32_mpeg2(&obj_bytes),
        vp_bytes.len(),
        crc32_mpeg2(&vp_bytes),
        face_dat.len(),
        crc32_mpeg2(&face_dat),
        zmap_dat.len(),
        crc32_mpeg2(&zmap_dat),
        cl_dat.len(),
        crc32_mpeg2(cl_dat),
        face_gim.len(),
        crc32_mpeg2(&face_gim),
        kuti_gim.len(),
        crc32_mpeg2(&kuti_gim),
    );
    let text_gpda = build_synthetic_gpda(&[
        ("scriptlist.txt.gz", b"_MP_TIG1\r\n"),
        ("scriptname.txt.gz", b"_MP_TIG1.txt\r\n"),
    ]);
    let mut z1 = Vec::new();
    z1.extend_from_slice(&1u32.to_le_bytes());
    z1.extend_from_slice(&12u32.to_le_bytes());
    let mut z2 = Vec::new();
    z2.extend_from_slice(&0u32.to_le_bytes());
    let mut z3 = Vec::new();
    z3.extend_from_slice(&1u32.to_le_bytes());
    z3.extend_from_slice(&0u32.to_le_bytes());
    z3.extend_from_slice(&10u32.to_le_bytes());
    let script_gpda = build_synthetic_gpda(&[("zz1.tmp", &z1), ("zz2.tmp", &z2), ("zz3.tmp", &z3)]);
    let first_dat = build_synthetic_gpda(&[
        ("seekmap.dat", sm_text.as_bytes()),
        ("text.dat", &text_gpda),
        ("script.dat", &script_gpda),
    ]);
    std::fs::write(root.join("PSP_GAME/USRDIR/first.dat"), &first_dat).unwrap();

    let vfs = MountedVfs::open(&root).unwrap();
    let mut rt = SceneRuntime::open(vfs, Some("_MP_TIG1")).unwrap();
    rt.set_verify_audio_headers(true);

    rt.update(0.1).unwrap();
    assert_eq!(*rt.block(), RuntimeBlock::Dialogue);
    assert_eq!(rt.state().stats.mp_models_loaded, 1);
    assert_eq!(rt.state().stats.mp_textures_loaded, 2);
    assert_eq!(rt.state().stats.mp_commands_handled, 10);
    assert!(rt.state().stats.resolution_errors.is_empty());

    for _ in 0..3 {
        rt.update(0.1).unwrap();
    }
    assert!(rt.state().stats.mp_meshes_evaluated >= 2);
    let mp = rt.state().motion_portrait.as_ref().unwrap();
    assert!(mp.instance.visible);
    assert!(mp.in_interactive_block);
    assert!(mp.instance.mouth_open > 0.5);
    assert_eq!(mp.instance.blink_min_ms, 1500);
    assert!((mp.instance.head_pose[0] + 1.5).abs() < 0.05);

    let mgr = SaveManager::new(&save_dir);
    let snap = rt.save_snapshot();
    assert!(snap.motion_portrait.is_some());
    mgr.save_slot(0, &snap).unwrap();
    let loaded = mgr.load_slot(0).unwrap();
    assert_eq!(loaded, snap);
    rt.restore_snapshot(loaded).unwrap();
    let restored = rt.state().motion_portrait.as_ref().unwrap();
    assert_eq!(restored.bundle_name, "MP_TAIGA03");
    assert!(restored.instance.visible);

    let _ = std::fs::remove_dir_all(&root);
    let _ = std::fs::remove_dir_all(&save_dir);
}

#[test]
fn drives_toradora_op803_topic_emotion_routing_location_and_inventory() {
    let unique = format!(
        "ogw_td_m6_test_{}_{}",
        std::process::id(),
        SaveSnapshot::now_unix()
    );
    let root = std::env::temp_dir().join(&unique);
    let save_dir = std::env::temp_dir().join(format!("{unique}_saves"));
    std::fs::create_dir_all(root.join("PSP_GAME/USRDIR")).unwrap();
    std::fs::write(
        root.join("UMD_DATA.BIN"),
        b"ULJS-00186|0000000000000000|0001|G             |",
    )
    .unwrap();

    let face_dat = ogw_motionportrait::build_synthetic_itom();
    let zmap_dat = ogw_motionportrait::build_synthetic_zmap();
    let cl_dat = b"backhair.gim,,,,\r\nbody01.gim,,,,\r\n,,,,\r\n,,,,\r\n,,,,\r\n,,,,\r\n,,,,\r\nkuti011.gim,,,,\r\n,,,,\r\n";
    let face_gim = build_synthetic_gim(16, 16);

    // Build mptable.dat (taiga.csv: index 0 = 喜① [slot 0], index 1 = 怒② [slot 3])
    let (taiga_csv, _, _) = encoding_rs::SHIFT_JIS.encode("喜①\r\n怒②\r\n哀①\r\n楽②\r\n");
    let mptable_gpda = build_synthetic_gpda(&[("taiga.csv", taiga_csv.as_ref())]);

    let (place_sjis, _, _) =
        encoding_rs::SHIFT_JIS.encode("BG007,２年Ｃ組教室,360,150,120,30,\r\n");
    let (item_sjis, _, _) = encoding_rs::SHIFT_JIS.encode("木刀,手乗りタイガーの愛用品\r\n");

    let pack_i32 =
        |vals: &[i32]| -> Vec<u8> { vals.iter().flat_map(|v| v.to_le_bytes()).collect() };
    let pack_i16 =
        |vals: &[i16]| -> Vec<u8> { vals.iter().flat_map(|v| v.to_le_bytes()).collect() };

    // OP 803: slot=0, entry_count=2, title="見つめる"
    // Option 0 ("熱く見つめる"): slot 0 (喜①) -> @9, slot 3 (怒②) -> @10
    // Option 1 ("そっと見つめる"): slot 0 (喜①) -> @9, slot 3 (怒②) -> @10
    let mut op803 = Vec::new();
    op803.extend_from_slice(&0u32.to_le_bytes());
    op803.extend_from_slice(&2u32.to_le_bytes());
    op803.extend_from_slice(&utf16_prefixed("見つめる"));
    for label in ["熱く見つめる", "そっと見つめる"] {
        op803.extend_from_slice(&utf16_prefixed(label));
        op803.extend_from_slice(&0u32.to_le_bytes()); // flag
        let targets: [u32; 8] = [9, 9, 9, 10, 9, 9, 9, 9];
        for t in targets {
            op803.extend_from_slice(&t.to_le_bytes());
        }
    }

    let op1004 = pack_i32(&[1, 12, 30]); // Calendar 12/30
    let op713 = pack_i32(&[0]); // Place index 0 -> ２年Ｃ組教室
    let op712 = pack_i16(&[1, 10, 20, -1, -1, -1]); // Multi-speaker mask
    let op904 = utf16_prefixed("D_ITM_000"); // Acquire item #0 (木刀)
    let mut op1102 = utf16_prefixed("駅前");
    op1102.extend_from_slice(&144i32.to_le_bytes());
    op1102.extend_from_slice(&82i32.to_le_bytes());
    let op1100 = pack_i32(&[0]);
    let op800 = pack_i16(&[16, 1, 0, 40, 0, -88, -1, 400, 0, 400]); // MP_TAIGA03
    let op804 = pack_i32(&[1, 0]); // Present slot 0

    let mut msg_joy = Vec::new();
    msg_joy.extend_from_slice(&(-1i16).to_le_bytes());
    msg_joy.extend_from_slice(&(-1i16).to_le_bytes());
    msg_joy.extend_from_slice(&utf16_prefixed("大河「喜①ルート！」"));

    let mut msg_anger = Vec::new();
    msg_anger.extend_from_slice(&(-1i16).to_le_bytes());
    msg_anger.extend_from_slice(&(-1i16).to_le_bytes());
    msg_anger.extend_from_slice(&utf16_prefixed("大河「怒②ルート！」"));

    let obj_bytes = build_synthetic_obj(
        "2009/03/23 00:00:00",
        &[
            (803, &op803),     // 0
            (1004, &op1004),   // 1
            (713, &op713),     // 2
            (712, &op712),     // 3
            (904, &op904),     // 4
            (1102, &op1102),   // 5
            (1100, &op1100),   // 6
            (800, &op800),     // 7
            (804, &op804),     // 8 -> yields MpTopicMenu!
            (100, &msg_joy),   // 9
            (100, &msg_anger), // 10
            (705, &[0; 4]),    // 11
        ],
    );
    let vp_bytes = build_synthetic_gpda(&[]);

    let mut archive = vec![0u8; 98304];
    archive[2048..2048 + obj_bytes.len()].copy_from_slice(&obj_bytes);
    archive[8192..8192 + vp_bytes.len()].copy_from_slice(&vp_bytes);
    archive[16384..16384 + face_dat.len()].copy_from_slice(&face_dat);
    archive[36864..36864 + zmap_dat.len()].copy_from_slice(&zmap_dat);
    archive[53248..53248 + cl_dat.len()].copy_from_slice(cl_dat);
    archive[57344..57344 + face_gim.len()].copy_from_slice(&face_gim);
    std::fs::write(root.join("PSP_GAME/USRDIR/resource.dat"), &archive).unwrap();

    let sm_text = format!(
        "resource.dat 0 98304 0 0 1 \r\n\
         \tscript.dat 2048 96256 0 0 1 \r\n\
         \t\t_MP_TIG1.dat 2048 96256 0 0 1 \r\n\
         \t\t\t_MP_TIG1.dat 2048 96256 0 0 3 \r\n\
         \t\t\t\t_MP_TIG1.obj.gz 2048 {} {} \r\n\
         \t\t\t\t_MP_TIG1.dat.gz 8192 {} {} \r\n\
         \t\t\t\t_MP_TIG1.dat 16384 65536 0 0 1 \r\n\
         \t\t\t\t\tMP_TAIGA03.dat 16384 65536 0 0 4 \r\n\
         \t\t\t\t\t\tface.dat 16384 {} {} \r\n\
         \t\t\t\t\t\tzmap.dat 36864 {} {} \r\n\
         \t\t\t\t\t\tchangelist.dat 53248 {} {} \r\n\
         \t\t\t\t\t\tbase.dat 57344 4096 0 0 1 \r\n\
         \t\t\t\t\t\t\tface.gim.gz 57344 {} {} \r\n",
        obj_bytes.len(),
        crc32_mpeg2(&obj_bytes),
        vp_bytes.len(),
        crc32_mpeg2(&vp_bytes),
        face_dat.len(),
        crc32_mpeg2(&face_dat),
        zmap_dat.len(),
        crc32_mpeg2(&zmap_dat),
        cl_dat.len(),
        crc32_mpeg2(cl_dat),
        face_gim.len(),
        crc32_mpeg2(&face_gim),
    );
    let text_gpda = build_synthetic_gpda(&[
        ("scriptlist.txt.gz", b"_MP_TIG1\r\n"),
        ("scriptname.txt.gz", b"_MP_TIG1.txt\r\n"),
        ("placename.txt.gz", place_sjis.as_ref()),
        ("ItemList.csv.gz", item_sjis.as_ref()),
        ("mptable.dat.gz", &mptable_gpda),
    ]);
    let mut z1 = Vec::new();
    z1.extend_from_slice(&1u32.to_le_bytes());
    z1.extend_from_slice(&12u32.to_le_bytes());
    let z2 = 0u32.to_le_bytes().to_vec();
    let mut z3 = Vec::new();
    z3.extend_from_slice(&2u32.to_le_bytes());
    for insn in [9u32, 10u32] {
        z3.extend_from_slice(&0u32.to_le_bytes());
        z3.extend_from_slice(&insn.to_le_bytes());
    }
    let script_gpda = build_synthetic_gpda(&[("zz1.tmp", &z1), ("zz2.tmp", &z2), ("zz3.tmp", &z3)]);
    let first_dat = build_synthetic_gpda(&[
        ("seekmap.dat", sm_text.as_bytes()),
        ("text.dat", &text_gpda),
        ("script.dat", &script_gpda),
    ]);
    std::fs::write(root.join("PSP_GAME/USRDIR/first.dat"), &first_dat).unwrap();

    let vfs = MountedVfs::open(&root).unwrap();
    let mut rt = SceneRuntime::open(vfs, Some("_MP_TIG1")).unwrap();
    rt.update(0.05).unwrap();

    // Stopped cleanly at OP 804 interactive MotionPortrait topic menu
    assert_eq!(*rt.block(), RuntimeBlock::MpTopicMenu);
    assert_eq!(rt.state().calendar_date, Some((1, 12, 30)));
    assert_eq!(rt.state().active_speaker_slots, vec![10, 20]);
    assert_eq!(rt.state().inventory.len(), 1);
    assert_eq!(rt.state().inventory[0].name, "木刀");
    assert_eq!(rt.state().map_pins.len(), 1);
    assert_eq!(rt.state().map_pins[0].name, "駅前");
    assert!(rt.state().map_overlay_active);

    let menu = rt.state().mp_topic_menu.as_ref().unwrap();
    assert_eq!(menu.character_key, "taiga");
    assert_eq!(menu.emotion_level, MpEmotionLevel::Joy1);
    assert_eq!(menu.slots.len(), 1);
    assert_eq!(menu.slots[0].title, "見つめる");

    // Expand topic 0 and pick intensity option 1 -> state_index(0) + option(1) = 1 -> 怒② (slot 3 -> @10!)
    rt.expand_mp_topic(0);
    let jumped = rt.choose_mp_topic_option(0, 1).unwrap();
    assert_eq!(jumped, 10);
    assert_eq!(*rt.block(), RuntimeBlock::Dialogue);
    assert!(rt
        .state()
        .dialogue
        .as_ref()
        .unwrap()
        .line
        .plain_text()
        .contains("怒②ルート"));

    // SaveSnapshot round-trips Toradora location, calendar, map pins, and inventory cleanly
    let mgr = SaveManager::new(&save_dir);
    let snap = rt.save_snapshot();
    mgr.save_slot(0, &snap).unwrap();
    let loaded = mgr.load_slot(0).unwrap();
    assert_eq!(loaded.calendar_date, Some((1, 12, 30)));
    assert_eq!(loaded.inventory.len(), 1);
    assert_eq!(loaded.inventory[0].name, "木刀");
    rt.restore_snapshot(loaded).unwrap();
    assert_eq!(rt.state().inventory[0].name, "木刀");
    assert_eq!(rt.state().map_pins[0].name, "駅前");

    let _ = std::fs::remove_dir_all(&root);
    let _ = std::fs::remove_dir_all(&save_dir);
}

#[test]
fn drives_oreimo_ois_hit_mask_and_op1600_op1700_document_popups() {
    let unique = format!(
        "ogw_oreimo_m6_test_{}_{}",
        std::process::id(),
        SaveSnapshot::now_unix()
    );
    let root = std::env::temp_dir().join(&unique);
    std::fs::create_dir_all(root.join("PSP_GAME/USRDIR")).unwrap();
    std::fs::create_dir_all(root.join("PSP_GAME/INSDIR")).unwrap();
    std::fs::write(
        root.join("UMD_DATA.BIN"),
        b"NPJH-50568|0000000000000000|0001|G             |",
    )
    .unwrap();
    let bgm_awb = build_synthetic_afs2(&[(0, b"HCA\0")], 32);
    std::fs::write(root.join("PSP_GAME/USRDIR/bgm.awb"), &bgm_awb).unwrap();

    let moc_bytes = ogw_live2d::build_synthetic_moc(1000, 1000, ogw_live2d::BlendMode::Alpha);
    let tex_gim = build_synthetic_gim(16, 16);
    let hit_txt = b"0000\r\n0110\r\n0110\r\n0000\r\n";

    let build_l2d_cmd = |sub: u32, slot: u32, words: &[u32]| -> Vec<u8> {
        let mut v = Vec::new();
        v.extend_from_slice(&sub.to_le_bytes());
        v.extend_from_slice(&slot.to_le_bytes());
        for &w in words {
            v.extend_from_slice(&w.to_le_bytes());
        }
        v
    };
    let load_cmd = build_l2d_cmd(2, 1, &[0, 1, 1, 0]);
    let pivot_cmd = build_l2d_cmd(14, 0, &[500.0f32.to_bits(), 500.0f32.to_bits()]);
    let scale_cmd = build_l2d_cmd(13, 0, &[0.20f32.to_bits(), 0.20f32.to_bits(), 0]);
    let pos_cmd = build_l2d_cmd(12, 0, &[240.0f32.to_bits(), 136.0f32.to_bits(), 0]);
    let show_cmd = build_l2d_cmd(3, 0, &[1]);

    let ois_mode = [0i32, 63]
        .iter()
        .flat_map(|v| v.to_le_bytes())
        .collect::<Vec<_>>();
    let doc_open = 0u32.to_le_bytes().to_vec();
    let mut doc_clue = 2u32.to_le_bytes().to_vec();
    doc_clue.extend_from_slice(&utf16_prefixed("ＤＶＤの持ち主は桐乃"));
    let doc_close = 1u32.to_le_bytes().to_vec();

    let mut doc_mail = 2u32.to_le_bytes().to_vec();
    for s in ["件名テスト", "黒猫", "2010年7月20日", "本文です"] {
        doc_mail.extend_from_slice(&utf16_prefixed(s));
    }

    let obj_bytes = build_synthetic_obj(
        "2012/05/17 00:00:00",
        &[
            (1500, &load_cmd),
            (1500, &pivot_cmd),
            (1500, &scale_cmd),
            (1500, &pos_cmd),
            (1500, &show_cmd),
            (1300, &ois_mode),
            (1600, &doc_open),
            (1600, &doc_clue),
            (1600, &doc_close),
            (1700, &doc_open),
            (1700, &doc_mail),
            (1700, &doc_close),
            (705, &[0; 4]),
        ],
    );
    let vp_bytes = build_synthetic_gpda(&[]);

    let mut archive = vec![0u8; 65536];
    archive[2048..2048 + moc_bytes.len()].copy_from_slice(&moc_bytes);
    archive[8192..8192 + tex_gim.len()].copy_from_slice(&tex_gim);
    archive[12288..12288 + hit_txt.len()].copy_from_slice(hit_txt);
    archive[16384..16384 + obj_bytes.len()].copy_from_slice(&obj_bytes);
    archive[24576..24576 + vp_bytes.len()].copy_from_slice(&vp_bytes);
    std::fs::write(root.join("PSP_GAME/INSDIR/RES.DAT"), &archive).unwrap();

    let sm_text = format!(
        "res.dat 0 65536 0 0 3 \r\n\
         \tlive2d 2048 10240 0 0 2 \r\n\
         \t\tlive2d_model 2048 6144 0 0 1 \r\n\
         \t\t\tkirino.moc 2048 {} {} \r\n\
         \t\tlive2d_texture 8192 4096 0 0 1 \r\n\
         \t\t\ttex0.gim 8192 {} {} \r\n\
         \timage_block 12288 4096 0 0 1 \r\n\
         \t\tblock_data 12288 4096 0 0 1 \r\n\
         \t\t\thit00.txt 12288 {} {} \r\n\
         \tscript 16384 16384 0 0 1 \r\n\
         \t\tAASTARTPOINT 16384 16384 0 0 1 \r\n\
         \t\t\t000 16384 16384 0 0 2 \r\n\
         \t\t\t\t000scriptAASTARTPOINT.obj.gz 16384 {} {} \r\n\
         \t\t\t\t001voicepack.gz 24576 {} {} \r\n",
        moc_bytes.len(),
        crc32_mpeg2(&moc_bytes),
        tex_gim.len(),
        crc32_mpeg2(&tex_gim),
        hit_txt.len(),
        crc32_mpeg2(hit_txt),
        obj_bytes.len(),
        crc32_mpeg2(&obj_bytes),
        vp_bytes.len(),
        crc32_mpeg2(&vp_bytes),
    );
    let sm_gpda = build_synthetic_gpda(&[("res.map.gz", sm_text.as_bytes())]);
    let text_gpda = build_synthetic_gpda(&[("scriptname.txt", b"AASTARTPOINT.txt\r\n")]);
    let mut z1 = Vec::new();
    z1.extend_from_slice(&1u32.to_le_bytes());
    z1.extend_from_slice(&13u32.to_le_bytes());
    let z2 = 0u32.to_le_bytes().to_vec();
    let z3 = 0u32.to_le_bytes().to_vec();
    let script_gpda = build_synthetic_gpda(&[("zz1.tmp", &z1), ("zz2.tmp", &z2), ("zz3.tmp", &z3)]);
    let first_dat = build_synthetic_gpda(&[
        ("seekmap", &sm_gpda),
        ("text", &text_gpda),
        ("script", &script_gpda),
    ]);
    std::fs::write(root.join("PSP_GAME/USRDIR/first.dat"), &first_dat).unwrap();

    let vfs = MountedVfs::open(&root).unwrap();
    let mut rt = SceneRuntime::open(vfs, None).unwrap();

    // Step 1: stops at OP 1600 Clue popup
    rt.update(0.05).unwrap();
    assert_eq!(*rt.block(), RuntimeBlock::DocumentPopup);
    assert!(rt.state().ois_active);
    let popup = rt.state().document_popup.as_ref().unwrap();
    assert!(popup.visible);
    assert_eq!(popup.kind, OreimoDocumentKind::ClueChat);
    assert_eq!(popup.lines, vec!["ＤＶＤの持ち主は桐乃"]);

    // Test Live2D hit*.txt hit-testing: center (240, 136) maps to (u=0.5, v=0.5) -> HIT!
    let hit = rt.hit_test_live2d_virtual(240.0, 136.0).unwrap();
    assert_eq!(hit.mask_name, "hit00.txt");
    assert_eq!(hit.zone_index, 0);
    assert!(rt.state().live2d_portraits.get(&0).unwrap().blush);
    // Edge corner (145, 45) maps to (u~0.025, v~0.045) -> MISS!
    assert!(rt.hit_test_live2d_virtual(145.0, 45.0).is_none());

    // Advance past Clue popup -> OP 1700 Mail/BBS popup
    rt.advance().unwrap();
    assert_eq!(*rt.block(), RuntimeBlock::DocumentPopup);
    let mail = rt.state().document_popup.as_ref().unwrap();
    assert!(mail.visible);
    assert_eq!(mail.kind, OreimoDocumentKind::MailBbs);
    assert_eq!(mail.title.as_deref(), Some("件名テスト"));
    assert_eq!(mail.author.as_deref(), Some("黒猫"));
    assert_eq!(mail.date.as_deref(), Some("2010年7月20日"));
    assert_eq!(mail.lines, vec!["本文です"]);

    // Advance past Mail popup -> closes & halts
    rt.advance().unwrap();
    assert_eq!(*rt.block(), RuntimeBlock::Halted);
    assert!(!rt.state().document_popup.as_ref().unwrap().visible);

    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn oreimo_tsuzuku_maps_flashback_bg_cutin_cg_and_flashback_filter() {
    let unique = format!(
        "ogw_oreimo_gen21_layers_{}_{}",
        std::process::id(),
        SaveSnapshot::now_unix()
    );
    let root = std::env::temp_dir().join(&unique);
    std::fs::create_dir_all(root.join("PSP_GAME/USRDIR")).unwrap();
    std::fs::create_dir_all(root.join("PSP_GAME/INSDIR")).unwrap();
    std::fs::write(
        root.join("UMD_DATA.BIN"),
        b"NPJH-50568|0000000000000000|0001|G             |",
    )
    .unwrap();
    std::fs::write(
        root.join("PSP_GAME/USRDIR/bgm.awb"),
        build_synthetic_afs2(&[(0, b"HCA\0")], 32),
    )
    .unwrap();

    let mut env = Vec::new();
    env.extend_from_slice(&1u16.to_le_bytes());
    env.extend_from_slice(&[1u8, 0u8]);
    for s in ["ULJS00358", "Prequel", "Save", "Detail"] {
        env.extend_from_slice(&utf16_prefixed(s));
    }
    env.extend_from_slice(&5u32.to_le_bytes());
    for s in [
        "NPJH50568",
        "NPJH50569",
        "NPJH50568",
        "Oreimo Tsuzuku Disc 1",
        "Save",
        "Detail",
    ] {
        env.extend_from_slice(&utf16_prefixed(s));
    }
    env.extend_from_slice(&7u32.to_le_bytes());
    std::fs::write(root.join("PSP_GAME/USRDIR/envpsp.dat"), &env).unwrap();

    let layer = |img: i32| -> Vec<u8> {
        [img, 255, 255, 0, 0, 100]
            .into_iter()
            .flat_map(i32::to_le_bytes)
            .collect()
    };
    let msg = |text: &str| -> Vec<u8> {
        let mut m = vec![0u8];
        m.extend_from_slice(&(-1i16).to_le_bytes());
        m.extend_from_slice(&(-1i16).to_le_bytes());
        m.extend_from_slice(&utf16_prefixed(text));
        m
    };
    let msg1 = msg("回想シーン");
    let msg2 = msg("ＣＧ表示");
    let msg3 = msg("通常へ戻る");
    let obj_bytes = build_synthetic_obj(
        "2012/05/17 00:00:00",
        &[
            (204, &layer(0)), // BG_SET img=0 -> image_bg[0]
            (208, &layer(6)), // EVENT_CG_SET img=6 -> image_bg[6] + flashback filter
            (100, &msg1),
            (212, &layer(0)), // CUTIN_SET img=0 -> image_event[0]
            (100, &msg2),
            (208, &layer(-1)), // clear flashback
            (100, &msg3),
            (705, &[0; 4]),
        ],
    );
    let vp_bytes = build_synthetic_gpda(&[]);

    let gim = build_synthetic_gim(16, 16);
    let mut archive = vec![0u8; 131072];
    let mut cursor = 2048usize;
    let mut put = |bytes: &[u8]| -> (usize, usize, u32) {
        let off = cursor;
        archive[off..off + bytes.len()].copy_from_slice(bytes);
        cursor = (off + bytes.len() + 2047) & !2047;
        (off, bytes.len(), crc32_mpeg2(bytes))
    };
    let mut bg_meta = Vec::new();
    for _ in 0..7 {
        bg_meta.push(put(&gim));
    }
    let event_meta = put(&gim);
    let (obj_off, obj_len, obj_crc) = put(&obj_bytes);
    let (vp_off, vp_len, vp_crc) = put(&vp_bytes);
    std::fs::write(root.join("PSP_GAME/INSDIR/RES.DAT"), &archive).unwrap();

    let bg_names = [
        "BG00A.gim",
        "BG00B.gim",
        "BG00C.gim",
        "BG00D.gim",
        "BG01A.gim",
        "BG01B.gim",
        "BG01C.gim",
    ];
    let mut sm = String::from("res.dat 0 131072 0 0 3 \r\n");
    sm.push_str("\timage_bg 2048 32768 0 0 7 \r\n");
    for (name, (off, len, crc)) in bg_names.iter().zip(bg_meta.iter()) {
        sm.push_str(&format!("\t\t{name} {off} {len} {crc} \r\n"));
    }
    sm.push_str("\timage_event 49152 16384 0 0 1 \r\n");
    sm.push_str(&format!(
        "\t\tCG001A.gim {} {} {} \r\n",
        event_meta.0, event_meta.1, event_meta.2
    ));
    sm.push_str("\tscript 65536 32768 0 0 1 \r\n");
    sm.push_str("\t\tAASTARTPOINT 65536 32768 0 0 1 \r\n");
    sm.push_str("\t\t\t000 65536 32768 0 0 2 \r\n");
    sm.push_str(&format!(
        "\t\t\t\t000scriptAASTARTPOINT.obj.gz {obj_off} {obj_len} {obj_crc} \r\n"
    ));
    sm.push_str(&format!(
        "\t\t\t\t001voicepack.gz {vp_off} {vp_len} {vp_crc} \r\n"
    ));
    let sm_gpda = build_synthetic_gpda(&[("res.map.gz", sm.as_bytes())]);
    let text_gpda = build_synthetic_gpda(&[("scriptname.txt", b"AASTARTPOINT.txt\r\n")]);
    let mut z1 = Vec::new();
    z1.extend_from_slice(&1u32.to_le_bytes());
    z1.extend_from_slice(&3u32.to_le_bytes());
    let z2 = 0u32.to_le_bytes().to_vec();
    let mut z3 = Vec::new();
    z3.extend_from_slice(&1u32.to_le_bytes());
    z3.extend_from_slice(&0u32.to_le_bytes());
    z3.extend_from_slice(&1u32.to_le_bytes());
    let script_gpda = build_synthetic_gpda(&[("zz1.tmp", &z1), ("zz2.tmp", &z2), ("zz3.tmp", &z3)]);
    let first_dat = build_synthetic_gpda(&[
        ("seekmap", &sm_gpda),
        ("text", &text_gpda),
        ("script", &script_gpda),
    ]);
    std::fs::write(root.join("PSP_GAME/USRDIR/first.dat"), &first_dat).unwrap();

    let vfs = MountedVfs::open(&root).unwrap();
    assert_eq!(vfs.features().generation, EngineGeneration::Gen2_1);
    let mut rt = SceneRuntime::open(vfs, None).unwrap();
    for _ in 0..5 {
        rt.update(0.1).unwrap();
    }

    // First dialogue: EVENT_CG_SET img=6 resolves image_bg/BG01C (not image_event/CG005A!),
    // counts as a background, and enables the sepia flashback filter.
    assert_eq!(*rt.block(), RuntimeBlock::Dialogue);
    let layers = &rt.state().layers;
    assert_eq!(
        layers[&LayerSlot::Background].asset_path.as_deref(),
        Some("res.dat/image_bg/BG00A.gim")
    );
    assert_eq!(
        layers[&LayerSlot::EventCg].asset_path.as_deref(),
        Some("res.dat/image_bg/BG01C.gim")
    );
    assert_eq!(
        rt.state().build_post_effect_state().filter_kind,
        ColorFilterKind::Flashback
    );
    assert_eq!(rt.state().stats.bg_resolved, 2);
    assert_eq!(rt.state().stats.cg_resolved, 0);
    let flashback_snap = rt.save_snapshot();

    // Advance: CUTIN_SET img=0 resolves image_event/CG001A, records CG unlock,
    // and the flashback filter stays active while EventCg is still present.
    rt.advance().unwrap();
    assert_eq!(*rt.block(), RuntimeBlock::Dialogue);
    assert_eq!(
        rt.state().layers[&LayerSlot::CutIn].asset_path.as_deref(),
        Some("res.dat/image_event/CG001A.gim")
    );
    assert_eq!(rt.state().stats.cg_resolved, 1);
    assert!(rt.state().unlocked_cgs.contains("NPJH-50568:0"));
    assert_eq!(
        rt.state().build_post_effect_state().filter_kind,
        ColorFilterKind::Flashback
    );

    // Gallery full-screen CG resolution still indexes image_event directly on Gen 2.1.
    let gallery_cg = rt
        .host_mut()
        .resolve_event_cg_asset(0)
        .expect("gallery CG 0");
    assert_eq!(gallery_cg.path, "res.dat/image_event/CG001A.gim");

    // Advance: clearing EVENT_CG_SET removes the flashback filter.
    rt.update(0.25).unwrap();
    rt.advance().unwrap();
    assert_eq!(*rt.block(), RuntimeBlock::Dialogue);
    assert!(!rt.state().layers.contains_key(&LayerSlot::EventCg));
    assert_eq!(
        rt.state().build_post_effect_state().filter_kind,
        ColorFilterKind::None
    );

    // Restoring a mid-flashback snapshot re-derives the flashback filter after reset.
    rt.restore_snapshot(flashback_snap).unwrap();
    assert!(rt.state().layers.contains_key(&LayerSlot::EventCg));
    assert_eq!(
        rt.state().build_post_effect_state().filter_kind,
        ColorFilterKind::Flashback
    );

    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn oreimo_portable_maps_flashback_bg_cutin_cg_and_gallery_event_cg() {
    let unique = format!(
        "ogw_oreimo_gen20_layers_{}_{}",
        std::process::id(),
        SaveSnapshot::now_unix()
    );
    let root = std::env::temp_dir().join(&unique);
    std::fs::create_dir_all(root.join("PSP_GAME/USRDIR")).unwrap();
    std::fs::create_dir_all(root.join("PSP_GAME/INSDIR")).unwrap();
    std::fs::write(
        root.join("UMD_DATA.BIN"),
        b"ULJS-00358|0000000000000000|0001|G             |",
    )
    .unwrap();
    std::fs::write(
        root.join("PSP_GAME/USRDIR/bgm.awb"),
        build_synthetic_afs2(&[(0, b"HCA\0")], 32),
    )
    .unwrap();

    let mut env = Vec::new();
    env.extend_from_slice(&1u16.to_le_bytes());
    env.extend_from_slice(&[1u8, 0u8]);
    for s in ["ULJS00358", "Oreimo Portable", "Save", "Detail"] {
        env.extend_from_slice(&utf16_prefixed(s));
    }
    env.extend_from_slice(&0u32.to_le_bytes());
    for s in [
        "ULJS00358",
        "",
        "ULJS00358",
        "Oreimo Portable",
        "Save",
        "Detail",
    ] {
        env.extend_from_slice(&utf16_prefixed(s));
    }
    env.extend_from_slice(&0u32.to_le_bytes());
    std::fs::write(root.join("PSP_GAME/USRDIR/envpsp.dat"), &env).unwrap();

    let layer = |img: i32| -> Vec<u8> {
        [img, 255, 255, 0, 0, 100]
            .into_iter()
            .flat_map(i32::to_le_bytes)
            .collect()
    };
    let msg = |text: &str| -> Vec<u8> {
        let mut m = vec![0u8];
        m.extend_from_slice(&(-1i16).to_le_bytes());
        m.extend_from_slice(&(-1i16).to_le_bytes());
        m.extend_from_slice(&utf16_prefixed(text));
        m
    };
    let msg1 = msg("line1");
    let msg2 = msg("line2");
    let msg3 = msg("line3");
    let msg4 = msg("line4");
    let obj_bytes = build_synthetic_obj(
        "2011/01/27 00:00:00",
        &[
            (204, &layer(0)), // BG_SET img=0 -> image_bg.dat[0]
            (208, &layer(6)), // EVENT_CG_SET img=6 -> image_bg.dat[6] + flashback filter
            (209, &layer(6)), // EVENT_CG_DIFF img=6 -> image_bg.dat[6] + flashback filter
            (100, &msg1),
            (212, &layer(0)), // CUTIN_SET img=0 -> image_event.dat[0] + unlock CG 0
            (100, &msg2),
            (213, &layer(1)), // CUTIN_ALT_SET img=1 -> image_event.dat[1] + unlock CG 1
            (100, &msg3),
            (208, &layer(-1)), // clear EventCg (EventCgDiff still active)
            (209, &layer(-1)), // clear EventCgDiff -> removes flashback filter
            (100, &msg4),
            (705, &[0; 4]),
        ],
    );
    let vp_bytes = build_synthetic_gpda(&[]);

    let gim = build_synthetic_gim(16, 16);
    let mut archive = vec![0u8; 131072];
    let mut cursor = 2048usize;
    let mut put = |bytes: &[u8]| -> (usize, usize, u32) {
        let off = cursor;
        archive[off..off + bytes.len()].copy_from_slice(bytes);
        cursor = (off + bytes.len() + 2047) & !2047;
        (off, bytes.len(), crc32_mpeg2(bytes))
    };
    let mut bg_meta = Vec::new();
    for _ in 0..7 {
        bg_meta.push(put(&gim));
    }
    let event0_meta = put(&gim);
    let event1_meta = put(&gim);
    let (obj_off, obj_len, obj_crc) = put(&obj_bytes);
    let (vp_off, vp_len, vp_crc) = put(&vp_bytes);
    std::fs::write(root.join("PSP_GAME/INSDIR/RES.DAT"), &archive).unwrap();

    let bg_names = [
        "BG00A.gim",
        "BG00B.gim",
        "BG00C.gim",
        "BG00D.gim",
        "BG01A.gim",
        "BG01B.gim",
        "BG01C.gim",
    ];
    let mut sm = String::from("resource.dat 0 131072 0 0 3 \r\n");
    sm.push_str("\timage_bg.dat 2048 32768 0 0 7 \r\n");
    for (name, (off, len, crc)) in bg_names.iter().zip(bg_meta.iter()) {
        sm.push_str(&format!("\t\t{name} {off} {len} {crc} \r\n"));
    }
    sm.push_str("\timage_event.dat 49152 16384 0 0 2 \r\n");
    sm.push_str(&format!(
        "\t\tCG001A.gim {} {} {} \r\n",
        event0_meta.0, event0_meta.1, event0_meta.2
    ));
    sm.push_str(&format!(
        "\t\tCG002A.gim {} {} {} \r\n",
        event1_meta.0, event1_meta.1, event1_meta.2
    ));
    sm.push_str("\tscript.dat 65536 32768 0 0 1 \r\n");
    sm.push_str("\t\tAASTARTPOINT.dat 65536 32768 0 0 1 \r\n");
    sm.push_str("\t\t\t000.dat 65536 32768 0 0 2 \r\n");
    sm.push_str(&format!(
        "\t\t\t\t000scriptAASTARTPOINT.obj.gz {obj_off} {obj_len} {obj_crc} \r\n"
    ));
    sm.push_str(&format!(
        "\t\t\t\t001voicepack.gz {vp_off} {vp_len} {vp_crc} \r\n"
    ));
    let text_gpda = build_synthetic_gpda(&[("scriptname.txt ", b"AASTARTPOINT.txt\r\n")]);
    let mut z1 = Vec::new();
    z1.extend_from_slice(&1u32.to_le_bytes());
    z1.extend_from_slice(&3u32.to_le_bytes());
    let z2 = 0u32.to_le_bytes().to_vec();
    let mut z3 = Vec::new();
    z3.extend_from_slice(&1u32.to_le_bytes());
    z3.extend_from_slice(&0u32.to_le_bytes());
    z3.extend_from_slice(&1u32.to_le_bytes());
    let script_gpda = build_synthetic_gpda(&[("zz1.tmp", &z1), ("zz2.tmp", &z2), ("zz3.tmp", &z3)]);
    let first_dat = build_synthetic_gpda(&[
        ("seekmap.dat ", sm.as_bytes()),
        ("text.dat ", &text_gpda),
        ("script.dat ", &script_gpda),
    ]);
    std::fs::write(root.join("PSP_GAME/USRDIR/first.dat"), &first_dat).unwrap();

    let vfs = MountedVfs::open(&root).unwrap();
    assert_eq!(vfs.features().generation, EngineGeneration::Gen2_0);
    let mut rt = SceneRuntime::open(vfs, None).unwrap();
    for _ in 0..5 {
        rt.update(0.1).unwrap();
    }

    // EVENT_CG_SET / EVENT_CG_DIFF img=6 resolve image_bg.dat/BG01C.gim (not image_event!),
    // count as backgrounds, do not unlock bogus CGs, and enable the flashback filter.
    assert_eq!(*rt.block(), RuntimeBlock::Dialogue);
    let layers = &rt.state().layers;
    assert_eq!(
        layers[&LayerSlot::Background].asset_path.as_deref(),
        Some("resource.dat/image_bg.dat/BG00A.gim")
    );
    assert_eq!(
        layers[&LayerSlot::EventCg].asset_path.as_deref(),
        Some("resource.dat/image_bg.dat/BG01C.gim")
    );
    assert_eq!(
        layers[&LayerSlot::EventCgDiff].asset_path.as_deref(),
        Some("resource.dat/image_bg.dat/BG01C.gim")
    );
    assert_eq!(
        rt.state().build_post_effect_state().filter_kind,
        ColorFilterKind::Flashback
    );
    assert_eq!(rt.state().stats.bg_resolved, 3);
    assert_eq!(rt.state().stats.cg_resolved, 0);
    assert!(rt.state().unlocked_cgs.is_empty());
    let flashback_snap = rt.save_snapshot();

    // CUTIN_SET img=0 resolves image_event.dat/CG001A.gim and unlocks CG 0.
    rt.advance().unwrap();
    assert_eq!(*rt.block(), RuntimeBlock::Dialogue);
    assert_eq!(
        rt.state().layers[&LayerSlot::CutIn].asset_path.as_deref(),
        Some("resource.dat/image_event.dat/CG001A.gim")
    );
    assert_eq!(rt.state().stats.cg_resolved, 1);
    assert!(rt.state().unlocked_cgs.contains("ULJS-00358:0"));
    assert_eq!(
        rt.state().build_post_effect_state().filter_kind,
        ColorFilterKind::Flashback
    );

    // CUTIN_ALT_SET img=1 resolves image_event.dat/CG002A.gim and unlocks CG 1.
    for _ in 0..3 {
        rt.update(0.1).unwrap();
    }
    rt.advance().unwrap();
    assert_eq!(*rt.block(), RuntimeBlock::Dialogue);
    assert_eq!(
        rt.state().layers[&LayerSlot::CutInAlt]
            .asset_path
            .as_deref(),
        Some("resource.dat/image_event.dat/CG002A.gim")
    );
    assert_eq!(rt.state().stats.cg_resolved, 2);
    assert!(rt.state().unlocked_cgs.contains("ULJS-00358:1"));

    // Gallery full-screen CG resolution indexes image_event directly on Gen 2.0, Gen 2.0c, Gen 2.1
    // (any fallthrough to `resolve_layer_gim(EventCg, 0)` would return `image_bg.dat/BG00A.gim`).
    for generation in [
        EngineGeneration::Gen2_0,
        EngineGeneration::Gen2_0c,
        EngineGeneration::Gen2_1,
    ] {
        rt.host.generation = generation;
        let gallery_cg = rt
            .host_mut()
            .resolve_event_cg_asset(0)
            .unwrap_or_else(|| panic!("gallery CG 0 for {generation:?}"));
        assert_eq!(gallery_cg.path, "resource.dat/image_event.dat/CG001A.gim");
    }
    rt.host.generation = EngineGeneration::Gen2_0;

    // Clearing both EventCg and EventCgDiff removes the flashback filter.
    for _ in 0..3 {
        rt.update(0.1).unwrap();
    }
    rt.advance().unwrap();
    assert_eq!(*rt.block(), RuntimeBlock::Dialogue);
    assert!(!rt.state().layers.contains_key(&LayerSlot::EventCg));
    assert!(!rt.state().layers.contains_key(&LayerSlot::EventCgDiff));
    assert_eq!(
        rt.state().build_post_effect_state().filter_kind,
        ColorFilterKind::None
    );

    // Restoring a mid-flashback snapshot re-derives the flashback filter after reset.
    rt.restore_snapshot(flashback_snap).unwrap();
    assert!(rt.state().layers.contains_key(&LayerSlot::EventCg));
    assert!(rt.state().layers.contains_key(&LayerSlot::EventCgDiff));
    assert_eq!(
        rt.state().build_post_effect_state().filter_kind,
        ColorFilterKind::Flashback
    );

    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn hot_swaps_multi_disc_preserving_shared_system_save() {
    let base = std::env::temp_dir().join(format!(
        "ogw_multidisc_runtime_test_{}_{}",
        std::process::id(),
        SaveSnapshot::now_unix()
    ));
    let save_dir = base.join("saves");
    let d1 = base.join("disc1");
    let d2 = base.join("disc2");

    let build_disc = |root: &std::path::Path, disc_num: u8, g_var: u32, g_val: i32, line: &str| {
        std::fs::create_dir_all(root.join("PSP_GAME/USRDIR")).unwrap();
        std::fs::create_dir_all(root.join("PSP_GAME/INSDIR")).unwrap();
        let (disc_id, flags) = if disc_num == 1 {
            ("NPJH-50568", [1u8, 0u8])
        } else {
            ("NPJH-50569", [0u8, 1u8])
        };
        let active_no_dash = disc_id.replace('-', "");
        std::fs::write(
            root.join("UMD_DATA.BIN"),
            format!("{disc_id}|0000000000000000|0001|G             |"),
        )
        .unwrap();
        std::fs::write(root.join("PSP_GAME/USRDIR/bgm.awb"), b"AFS2").unwrap();

        let mut env = Vec::new();
        env.extend_from_slice(&1u16.to_le_bytes());
        env.extend_from_slice(&flags);
        for s in ["ULJS00358", "Prequel", "Save", "Detail"] {
            env.extend_from_slice(&utf16_prefixed(s));
        }
        env.extend_from_slice(&5u32.to_le_bytes());
        for s in [
            "NPJH50568",
            "NPJH50569",
            &active_no_dash,
            &format!("Oreimo Tsuzuku Disc {disc_num}"),
            "Save",
            "Detail",
        ] {
            env.extend_from_slice(&utf16_prefixed(s));
        }
        env.extend_from_slice(&7u32.to_le_bytes());
        std::fs::write(root.join("PSP_GAME/USRDIR/envpsp.dat"), &env).unwrap();

        // OP 0: G[g_var] = g_val; OP 100: MSG; OP 705: RETURN
        let mut set_g = Vec::new();
        set_g.extend_from_slice(&1u32.to_le_bytes()); // Global
        set_g.extend_from_slice(&g_var.to_le_bytes());
        set_g.extend_from_slice(&0u32.to_le_bytes()); // Set
        set_g.extend_from_slice(&g_val.to_le_bytes());

        let mut msg = vec![0u8];
        msg.extend_from_slice(&(-1i16).to_le_bytes());
        msg.extend_from_slice(&(-1i16).to_le_bytes());
        msg.extend_from_slice(&utf16_prefixed(line));

        let obj = build_synthetic_obj(
            "2012/05/17 00:00:00",
            &[(0, &set_g), (100, &msg), (705, &[0; 4])],
        );
        let vp = build_synthetic_gpda(&[]);
        let mut archive = vec![0u8; 16384];
        archive[2048..2048 + obj.len()].copy_from_slice(&obj);
        archive[8192..8192 + vp.len()].copy_from_slice(&vp);
        std::fs::write(root.join("PSP_GAME/INSDIR/RES.DAT"), &archive).unwrap();

        let sm = format!(
            "res.dat 0 16384 0 0 1 \r\n\
             \tscript 2048 12288 0 0 1 \r\n\
             \t\tAASTARTPOINT 2048 12288 0 0 1 \r\n\
             \t\t\t000 2048 12288 0 0 2 \r\n\
             \t\t\t\t000scriptAASTARTPOINT.obj.gz 2048 {} {} \r\n\
             \t\t\t\t001voicepack.gz 8192 {} {} \r\n",
            obj.len(),
            crc32_mpeg2(&obj),
            vp.len(),
            crc32_mpeg2(&vp),
        );
        let sm_gpda = build_synthetic_gpda(&[("res.map.gz", sm.as_bytes())]);
        let text_gpda = build_synthetic_gpda(&[("scriptname.txt", b"AASTARTPOINT.txt\r\n")]);
        let mut z1 = Vec::new();
        z1.extend_from_slice(&1u32.to_le_bytes());
        z1.extend_from_slice(&3u32.to_le_bytes());
        let z2 = 0u32.to_le_bytes().to_vec();
        let mut z3 = Vec::new();
        z3.extend_from_slice(&1u32.to_le_bytes());
        z3.extend_from_slice(&0u32.to_le_bytes());
        z3.extend_from_slice(&1u32.to_le_bytes());
        let script_gpda =
            build_synthetic_gpda(&[("zz1.tmp", &z1), ("zz2.tmp", &z2), ("zz3.tmp", &z3)]);
        let first_dat = build_synthetic_gpda(&[
            ("seekmap", &sm_gpda),
            ("text", &text_gpda),
            ("script", &script_gpda),
        ]);
        std::fs::write(root.join("PSP_GAME/USRDIR/first.dat"), &first_dat).unwrap();
    };

    build_disc(&d1, 1, 7, 42, "ディスク１のテスト");
    build_disc(&d2, 2, 8, 99, "ディスク２のテスト");

    let mount = MultiDiscMount::open_discs(&[d1.clone(), d2.clone()], &[], true).unwrap();
    let mut rt = SceneRuntime::open_multi_disc(mount, None).unwrap();
    assert_eq!(rt.logical_series_id(), "NPJH-50568");
    assert!(rt.can_switch_disc());

    let mgr = SaveManager::new(&save_dir);
    let mut sys = mgr
        .load_or_init_system_save(rt.logical_series_id())
        .unwrap();

    // Execute Disc 1: sets G[7]=42 and marks Disc 1 msg #0 read
    rt.update(0.05).unwrap();
    assert_eq!(*rt.block(), RuntimeBlock::Dialogue);
    assert_eq!(rt.vm().get_var(ogw_script::VarScope::Global, 7), 42);
    assert!(rt.vm().state().read_messages.contains(&0));

    // Hot-swap to Disc 2 and persist system.json
    let new_disc = rt.switch_next_disc(None, &mut sys).unwrap();
    assert_eq!(new_disc, "NPJH-50569");
    mgr.save_system_save(&sys).unwrap();
    assert_eq!(rt.vm().get_var(ogw_script::VarScope::Global, 7), 42);

    // Execute Disc 2: sets G[8]=99 and marks Disc 2 msg #0 read
    rt.update(0.05).unwrap();
    assert_eq!(*rt.block(), RuntimeBlock::Dialogue);
    assert_eq!(rt.vm().get_var(ogw_script::VarScope::Global, 8), 99);
    sys = rt.export_system_save(Some(&sys));
    mgr.save_system_save(&sys).unwrap();

    // Reload system.json fresh from disk & hot-swap back to Disc 1
    let mut reloaded_sys = mgr.load_system_save().unwrap().unwrap();
    let back_disc = rt.switch_disc(0, None, &mut reloaded_sys).unwrap();
    assert_eq!(back_disc, "NPJH-50568");
    assert_eq!(rt.vm().get_var(ogw_script::VarScope::Global, 7), 42);
    assert_eq!(rt.vm().get_var(ogw_script::VarScope::Global, 8), 99);
    assert!(rt.vm().state().read_messages.contains(&0));

    let _ = std::fs::remove_dir_all(&base);
}

#[test]
fn drives_gpu_transitions_flash_shake_and_color_grading_filters() {
    let mut state = SceneState::default();
    assert!(state.build_post_effect_state().is_identity());

    // Trigger iris transition to black (`OP 202` mode 5)
    state
        .scene_transition
        .start(TransitionKind::IrisIn, 400, true, [0.0, 0.0, 0.0]);
    state.scene_transition.update(0.2);
    let eff = state.build_post_effect_state();
    assert_eq!(eff.transition_kind, TransitionKind::IrisIn);
    assert!((eff.transition_progress - 0.5).abs() < 0.02);
    assert!(eff.transition_to_color);

    // Trigger crossfade snapshot flag (`OP 204` BG transition)
    state
        .scene_transition
        .start(TransitionKind::WipeLeft, 500, false, [0.0; 3]);
    assert!(state.scene_transition.take_snapshot_flag());
    assert!(!state.scene_transition.take_snapshot_flag());

    // Trigger full-screen white flash (`OP 203`), camera shake (`OP 407`), and sepia flashback filter (`OP 403`)
    state.screen_overlay.apply(0xFFFFFF, 255, 0, 500, 0, true);
    state.camera.start_shake(10.0, 6.0, 500);
    state
        .color_grading
        .set(ColorFilterKind::Sepia, 0.9, [1.0, 0.9, 0.78], 0);
    state.screen_overlay.update(0.1);
    state.camera.update(0.05);
    state.color_grading.update(0.05);

    let pe = state.build_post_effect_state();
    assert!(!pe.is_identity());
    assert_eq!(pe.filter_kind, ColorFilterKind::Sepia);
    assert!((pe.filter_strength - 0.9).abs() < 1e-4);
    assert!(pe.flash_alpha > 0.5);
    assert!(pe.shake_offset_uv[0].abs() > 0.0 || pe.shake_offset_uv[1].abs() > 0.0);

    // Monochrome and tint switches + clear
    state
        .color_grading
        .set(ColorFilterKind::Monochrome, 1.0, [1.0; 3], 0);
    assert_eq!(
        state.build_post_effect_state().filter_kind,
        ColorFilterKind::Monochrome
    );
    state
        .color_grading
        .set(ColorFilterKind::Tint, 0.75, [0.7, 0.8, 1.2], 0);
    assert_eq!(
        state.build_post_effect_state().filter_kind,
        ColorFilterKind::Tint
    );
    state.color_grading.clear(0);
    assert_eq!(
        state.build_post_effect_state().filter_kind,
        ColorFilterKind::None
    );
}

#[test]
fn layer_source_uv_handles_padded_and_clean_hd_dimensions() {
    let gim = |w: u32, h: u32| DecodedGim {
        width: w,
        height: h,
        rgba: Vec::new(),
        pixel_format: ogw_gfx::GimPixelFormat::Rgba8888,
        swizzled: false,
        file_info: None,
    };
    let padded_uv = [0.0, 0.0, 480.0 / 512.0, 1.0];
    assert_eq!(layer_source_uv(&gim(512, 272)), padded_uv);
    assert_eq!(layer_source_uv(&gim(1024, 544)), padded_uv);
    assert_eq!(layer_source_uv(&gim(2048, 1088)), padded_uv);
    assert_eq!(layer_source_uv(&gim(960, 544)), [0.0, 0.0, 1.0, 1.0]);
    assert_eq!(layer_source_uv(&gim(1920, 1088)), [0.0, 0.0, 1.0, 1.0]);
    assert_eq!(layer_source_uv(&gim(1280, 720)), [0.0, 0.0, 1.0, 1.0]);

    let uv_399 = layer_source_uv_for_generation(EngineGeneration::Gen1_0, &gim(512, 399));
    let expected_span_399 = (512.0 * 272.0 / 480.0) / 399.0;
    assert_eq!(uv_399[0], 0.0);
    assert_eq!(uv_399[2], 1.0);
    assert!(((uv_399[3] - uv_399[1]) - expected_span_399).abs() < 1e-5);
    assert!((uv_399[1] - (1.0 - expected_span_399) * 0.5).abs() < 1e-5);

    let uv_352 = layer_source_uv_for_generation(EngineGeneration::Gen1_0, &gim(512, 352));
    let expected_span_352 = (512.0 * 272.0 / 480.0) / 352.0;
    assert!(((uv_352[3] - uv_352[1]) - expected_span_352).abs() < 1e-5);

    // Exact 512x272 and 480x272 fall back to standard layer_source_uv behavior.
    assert_eq!(
        layer_source_uv_for_generation(EngineGeneration::Gen1_0, &gim(512, 272)),
        padded_uv
    );
    assert_eq!(
        layer_source_uv_for_generation(EngineGeneration::Gen1_0, &gim(480, 272)),
        [0.0, 0.0, 1.0, 1.0]
    );
    // Non-Gen1.0 leaves 512x399 untouched.
    assert_eq!(
        layer_source_uv_for_generation(EngineGeneration::Gen2_0, &gim(512, 399)),
        [0.0, 0.0, 1.0, 1.0]
    );
}

#[test]
fn loose_png_overrides_shadow_bg_standalone_portrait_and_multilayer_bundle() {
    let unique = format!(
        "ogw_loose_png_scene_test_{}_{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    );
    let disc = std::env::temp_dir().join(format!("{unique}_disc"));
    let ov_dir = std::env::temp_dir().join(format!("{unique}_mods"));
    std::fs::create_dir_all(disc.join("PSP_GAME/USRDIR")).unwrap();
    std::fs::create_dir_all(disc.join("PSP_GAME/INSDIR")).unwrap();
    std::fs::write(
        disc.join("UMD_DATA.BIN"),
        b"NPJH-50568|0000000000000000|0001|G             |",
    )
    .unwrap();

    // Synthetic BG + standalone portrait + layered character GPDA bundle.
    let bg_gim = build_synthetic_gim(16, 16);
    let ch00_gim = build_synthetic_gim(12, 18);
    let ch01_base = build_synthetic_gim(8, 8);
    let ch01_sheet = build_synthetic_gim(4, 18);
    let ch01_bundle = build_synthetic_gpda(&[
        ("base.txt", b"0,0,8,8\n"),
        ("frame.txt", b"2,2,4,4\n3,4,2,2\n"),
        ("base.gim", &ch01_base),
        ("expr0.gim", &ch01_sheet),
    ]);
    let obj0 = build_synthetic_obj("2012/01/01 00:00:00", &[(705, &[0u8; 4])]);

    let mut archive = vec![0u8; 32768];
    let bg_off = 0usize;
    let ch00_off = 4096usize;
    let ch01_off = 8192usize;
    let obj_off = 16384usize;
    archive[bg_off..bg_off + bg_gim.len()].copy_from_slice(&bg_gim);
    archive[ch00_off..ch00_off + ch00_gim.len()].copy_from_slice(&ch00_gim);
    archive[ch01_off..ch01_off + ch01_bundle.len()].copy_from_slice(&ch01_bundle);
    archive[obj_off..obj_off + obj0.len()].copy_from_slice(&obj0);
    std::fs::write(disc.join("PSP_GAME/INSDIR/RES.DAT"), &archive).unwrap();

    let sm = format!(
        "res.dat 0 32768 0 0 3 \r\n\
         \timage_bg 0 4096 0 0 1 \r\n\
         \t\tBG00A.gim {bg_off} {} {} \r\n\
         \timage_charactor 4096 12288 0 0 2 \r\n\
         \t\tCH00.gim {ch00_off} {} {} \r\n\
         \t\tCH01.gim {ch01_off} {} {} \r\n\
         \tscript 16384 4096 0 0 1 \r\n\
         \t\tAASTARTPOINT 16384 4096 0 0 1 \r\n\
         \t\t\t000 16384 4096 0 0 1 \r\n\
         \t\t\t\tAASTARTPOINT.obj.gz {obj_off} {} {} \r\n",
        bg_gim.len(),
        crc32_mpeg2(&bg_gim),
        ch00_gim.len(),
        crc32_mpeg2(&ch00_gim),
        ch01_bundle.len(),
        crc32_mpeg2(&ch01_bundle),
        obj0.len(),
        crc32_mpeg2(&obj0),
    );
    let sm_gpda = build_synthetic_gpda(&[("res.map.gz", sm.as_bytes())]);
    let text_gpda = build_synthetic_gpda(&[("scriptname.txt", b"AASTARTPOINT.txt\r\n")]);
    let script_gpda = build_synthetic_gpda(&[
        ("zz1.tmp", &0u32.to_le_bytes()),
        ("zz2.tmp", &0u32.to_le_bytes()),
        ("zz3.tmp", &0u32.to_le_bytes()),
    ]);
    let first_dat = build_synthetic_gpda(&[
        ("seekmap", &sm_gpda),
        ("text", &text_gpda),
        ("script", &script_gpda),
    ]);
    std::fs::write(disc.join("PSP_GAME/USRDIR/first.dat"), &first_dat).unwrap();

    // Write loose HD PNG overrides under <override>/<DISC_ID>/.
    let solid_png = |w: u32, h: u32, px: [u8; 4]| {
        let rgba: Vec<u8> = px
            .iter()
            .copied()
            .cycle()
            .take((w * h * 4) as usize)
            .collect();
        ogw_gfx::encode_png_rgba(w, h, &rgba).unwrap()
    };
    let scoped = ov_dir.join("NPJH-50568");
    std::fs::create_dir_all(scoped.join("image_bg")).unwrap();
    std::fs::create_dir_all(scoped.join("image_charactor/CH01")).unwrap();
    std::fs::write(
        scoped.join("image_bg/BG00A.png"),
        solid_png(32, 18, [255, 10, 20, 255]),
    )
    .unwrap();
    std::fs::write(
        scoped.join("image_charactor/CH00.png"),
        solid_png(24, 36, [10, 240, 20, 255]),
    )
    .unwrap();
    std::fs::write(
        scoped.join("image_charactor/CH01/layer_00.png"),
        solid_png(16, 16, [20, 30, 250, 255]),
    )
    .unwrap();

    let mount = MultiDiscMount::open_discs(&[disc], &[ov_dir], false).unwrap();
    let mut rt = SceneRuntime::open_multi_disc(mount, None).unwrap();

    // 1. Seekmap BG shadowed by 32x18 PNG.
    let bg = rt
        .host
        .assets
        .resolve_layer_gim(&mut rt.host.vfs, LayerSlot::Background, 0)
        .unwrap()
        .expect("BG resolved");
    assert_eq!((bg.layers[0].width, bg.layers[0].height), (32, 18));
    assert_eq!(&bg.layers[0].rgba[0..4], &[255, 10, 20, 255]);

    // 2. Standalone portrait PNG preserves original disc dimensions via logical_size.
    let ch00 = rt
        .host
        .assets
        .resolve_portrait_bundle(&mut rt.host.vfs, 0)
        .unwrap()
        .expect("CH00 resolved");
    assert_eq!((ch00.layers[0].width, ch00.layers[0].height), (24, 36));
    assert_eq!(ch00.logical_size, Some([12, 18]));
    assert!(ch00.layout.is_none());
    let mut p0 = StaticSpritePortrait::new(0);
    p0.set_asset_with_layout(ch00.path, ch00.layers, ch00.layout);
    p0.logical_size = ch00.logical_size;
    p0.set_position(240.0, 20.0);
    assert_eq!(p0.dest_rect_virtual(24, 36), [234.0, 20.0, 12.0, 18.0]);

    // 3. Multi-layer override replaces layer_00 at 2x while preserving SpriteSheetLayout.
    let ch01 = rt
        .host
        .assets
        .resolve_portrait_bundle(&mut rt.host.vfs, 1)
        .unwrap()
        .expect("CH01 resolved");
    assert!(ch01.layout.is_some());
    assert_eq!((ch01.layers[0].width, ch01.layers[0].height), (16, 16));
    assert_eq!(&ch01.layers[0].rgba[0..4], &[20, 30, 250, 255]);
    assert_eq!(ch01.logical_size, None);
    let mut p1 = StaticSpritePortrait::new(1);
    p1.set_asset_with_layout(ch01.path, ch01.layers, ch01.layout);
    p1.set_position(240.0, 10.0);
    p1.set_scale_pct(100);
    let composed = p1
        .composed_sprite_mut()
        .expect("layered HD override composes");
    assert_eq!((composed.image.width, composed.image.height), (16, 16));
    assert_eq!(composed.dest_rect, [236.0, 10.0, 8.0, 8.0]);
    // Outer corner shows 2x blue base PNG; inner face patch scaled from 1x disc sheet keeps GIM color.
    assert_eq!(&composed.image.rgba[0..4], &[20, 30, 250, 255]);
    let face_idx = (4 * 16 + 4) * 4;
    assert_eq!(
        &composed.image.rgba[face_idx..face_idx + 4],
        &[64, 128, 220, 255]
    );

    // 4. Toggling allow_png_overrides(false) clears caches and reverts to disc GIMs.
    rt.set_allow_png_overrides(false);
    let bg_disc = rt
        .host
        .assets
        .resolve_layer_gim(&mut rt.host.vfs, LayerSlot::Background, 0)
        .unwrap()
        .expect("disc BG resolved");
    assert_eq!(
        (bg_disc.layers[0].width, bg_disc.layers[0].height),
        (16, 16)
    );
    let ch00_disc = rt
        .host
        .assets
        .resolve_portrait_bundle(&mut rt.host.vfs, 0)
        .unwrap()
        .expect("disc CH00 resolved");
    assert_eq!(
        (ch00_disc.layers[0].width, ch00_disc.layers[0].height),
        (12, 18)
    );
    assert_eq!(ch00_disc.logical_size, None);

    let _ = std::fs::remove_dir_all(std::env::temp_dir().join(format!("{unique}_disc")));
    let _ = std::fs::remove_dir_all(std::env::temp_dir().join(format!("{unique}_mods")));
}

#[test]
fn applies_lbd_variant_flag_caches_motions_and_handles_toaru_live2d_and_sup_ops() {
    use ogw_live2d::{build_synthetic_lbd, LbdBundle};
    use ogw_script::{IrOp, ObjOperands, VmHost};
    use std::sync::Arc;

    // Minimal v9 .moc containing PARAM_WANSHO (0.0..1.0, default 1.0) and PARAM_ANGLE_X.
    let mut moc = Vec::new();
    moc.extend_from_slice(ogw_live2d::MOC_MAGIC);
    moc.push(9);
    let write_num = |buf: &mut Vec<u8>, val: usize| {
        if val < 0x80 {
            buf.push(val as u8);
        } else {
            buf.push(((val >> 7) as u8 & 0x7F) | 0x80);
            buf.push((val as u8) & 0x7F);
        }
    };
    let write_str = |buf: &mut Vec<u8>, cno: usize, s: &str| {
        write_num(buf, cno);
        write_num(buf, s.len());
        buf.extend_from_slice(s.as_bytes());
    };
    write_num(&mut moc, 136); // ModelImpl
    write_num(&mut moc, 137); // ParamDefSet
    write_num(&mut moc, 15);
    write_num(&mut moc, 2);
    for (pid, mn, mx, df) in [
        ("PARAM_ANGLE_X", -30.0f32, 30.0f32, 0.0f32),
        ("PARAM_WANSHO", 0.0f32, 1.0f32, 1.0f32),
    ] {
        write_num(&mut moc, 131);
        moc.extend_from_slice(&mn.to_be_bytes());
        moc.extend_from_slice(&mx.to_be_bytes());
        moc.extend_from_slice(&df.to_be_bytes());
        write_str(&mut moc, 60, pid);
    }
    write_num(&mut moc, 15); // parts
    write_num(&mut moc, 0);
    moc.extend_from_slice(&1000i32.to_be_bytes());
    moc.extend_from_slice(&1000i32.to_be_bytes());
    moc.extend_from_slice(&ogw_live2d::MOC_EOF_SENTINEL.to_be_bytes());

    let idle_mtn = b"# Live2D Animator Motion Data\r\n$fps=30\r\nPARAM_ANGLE_X=10,10,10\r\n";
    let mut raw_lbd = build_synthetic_lbd(
        &moc,
        &[],
        &[("mot01H", idle_mtn)],
        &["PARAM_ANGLE_X", "PARAM_WANSHO"],
        Some("PARAM_WANSHO"),
    );
    // Mark mot01H chunk type=2 payload flags word = 1 (looping idle motion).
    let fco = u32::from_le_bytes(raw_lbd[4..8].try_into().unwrap()) as usize;
    let mut pos = fco;
    while pos + 16 <= raw_lbd.len() {
        let ct = u32::from_le_bytes(raw_lbd[pos..pos + 4].try_into().unwrap());
        let cl = u32::from_le_bytes(raw_lbd[pos + 4..pos + 8].try_into().unwrap()) as usize;
        if ct == 2 {
            raw_lbd[pos + 16..pos + 20].copy_from_slice(&1u32.to_le_bytes());
            break;
        }
        pos += cl;
    }

    let lbd = LbdBundle::parse(&raw_lbd).unwrap();
    let parsed_moc = Arc::new(lbd.parse_moc().unwrap());
    let mut actor0 = Live2dPortraitActor::new(
        0,
        0,
        "mikoto.lbd".into(),
        Arc::clone(&parsed_moc),
        vec![],
        vec![],
        vec![],
    );
    let mut actor1 = Live2dPortraitActor::new(
        1,
        0,
        "kuroko_no_wanshou.lbd".into(),
        parsed_moc,
        vec![],
        vec![],
        vec![],
    );
    actor0.visible = true;
    actor1.visible = true;
    crate::scene::host_vm::apply_lbd_bundle_metadata(&mut actor1, &lbd);

    // type=7 flag with param_b=0 pins PARAM_WANSHO to 0.0 so armband stays hidden even after update().
    assert_eq!(actor1.instance.get_param("PARAM_WANSHO"), Some(0.0));
    assert!(actor1.lbd_motions.contains_key("mot01h"));

    let unique = format!(
        "ogw_toaru_lbd_sup_test_{}_{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    );
    let root = std::env::temp_dir().join(&unique);
    let usr_dir = root.join("PSP_GAME/USRDIR");
    std::fs::create_dir_all(&usr_dir).unwrap();
    std::fs::write(
        root.join("UMD_DATA.BIN"),
        b"NPJH-50700|0000000000000000|0001|G             |",
    )
    .unwrap();
    let mut ssb = Vec::new();
    for w in [0x0Du32, 0, 4, 0, 0x0Fu32] {
        ssb.extend_from_slice(&w.to_le_bytes());
    }
    let data_cpk = ogw_vfs::build_synthetic_cpk(
        1,
        2048,
        &[("", "D1_0700_KMJ.ssb", 0, ssb.len() as u64, &ssb)],
    );
    let strm_cpk = ogw_vfs::build_synthetic_cpk(1, 2048, &[]);
    std::fs::write(usr_dir.join("DATA.cpk"), &data_cpk).unwrap();
    std::fs::write(usr_dir.join("STRM.cpk"), &strm_cpk).unwrap();
    let mut host = SceneHost::open(MountedVfs::open(&root).unwrap()).unwrap();
    assert_eq!(host.generation(), EngineGeneration::CpkSsb);
    host.state.live2d_portraits.insert(0, actor0);
    host.state.live2d_portraits.insert(1, actor1);

    // SYS 124 moves slot 0 offscreen left (-240), stages slot 1 offscreen right (1200, dur=0)
    // hidden without warning, then slides slot 1 to center (240, dur=1000) and waits on SYS 129.
    host.on_game_command(
        124,
        "TOARU_L2D_POS",
        &ObjOperands::FixedI32(vec![0, -240, -136, -120, 0]),
    );
    host.on_game_command(
        124,
        "TOARU_L2D_POS",
        &ObjOperands::FixedI32(vec![1, 1200, -136, -121, 0]),
    );
    assert!(!host.state.live2d_portraits[&1].visible);
    host.diagnostics
        .check_scene_anomalies(&host.state, &crate::AssetResolutionStats::default());
    assert!(
        !host
            .diagnostics
            .warnings_and_errors()
            .iter()
            .any(|e| e.code == "offscreen_portrait"),
        "offscreen-staged Live2D actor must not trigger offscreen_portrait"
    );

    host.on_game_command(
        124,
        "TOARU_L2D_POS",
        &ObjOperands::FixedI32(vec![1, 240, -136, -121, 1000]),
    );
    assert!(host.state.live2d_portraits[&1].visible);
    assert!(host.state.live2d_portraits[&1].is_intentional_offscreen_tween());
    host.diagnostics
        .check_scene_anomalies(&host.state, &crate::AssetResolutionStats::default());
    assert!(
        !host
            .diagnostics
            .warnings_and_errors()
            .iter()
            .any(|e| e.code == "offscreen_portrait"),
        "slide-in Live2D tween must not trigger offscreen_portrait"
    );
    host.on_game_command(
        125,
        "TOARU_L2D_MOTION",
        &ObjOperands::NamedStringArgs {
            tag: "mot01H".into(),
            args: vec![1],
        },
    );
    host.on_game_command(
        126,
        "TOARU_L2D_EXPR",
        &ObjOperands::FixedI32(vec![1, 3, 500]),
    );
    host.on_game_command(128, "TOARU_L2D_SYNC_128", &ObjOperands::FixedI32(vec![1]));
    host.on_game_command(129, "TOARU_L2D_SYNC_129", &ObjOperands::FixedI32(vec![1]));
    assert_eq!(host.take_pending_wait_ms(), Some(1000));

    // Completing the wait/tween lands slot 1 cleanly at x = 240.
    host.state
        .live2d_portraits
        .get_mut(&1)
        .unwrap()
        .finish_position_tween();

    let a0 = &host.state.live2d_portraits[&0];
    assert_eq!(a0.x, -240.0);
    assert!((a0.y - 272.0 * 0.32).abs() < 1e-3);

    let a1 = host.state.live2d_portraits.get_mut(&1).unwrap();
    assert_eq!(a1.x, 240.0);
    assert_eq!(a1.remaining_pos_duration_secs(), 0.0);
    assert!(a1.visible, "SYS 128/129 must not hide active speaker");
    assert_eq!(a1.expression_id, 3);
    assert!(a1.idle_motion_id.is_some());
    a1.instance.update(0.1);
    assert_eq!(a1.instance.get_param("PARAM_WANSHO"), Some(0.0));
    assert!((a1.instance.get_param("PARAM_ANGLE_X").unwrap() - 10.0).abs() < 1e-3);

    // .SUP positioning / hide commands address slot directly.
    let mut sup = StaticSpritePortrait::new(2);
    sup.show(255, 255, 0);
    host.state.portraits.insert(2, sup);
    host.on_game_command(
        78,
        "TOARU_SUP_POS",
        &ObjOperands::FixedI32(vec![2, 100, 307, 0]),
    );
    assert_eq!(host.state.portraits[&2].x, 100.0);
    assert_eq!(host.state.portraits[&2].y, 307.0);
    host.on_game_command(75, "TOARU_SUP_HIDE", &ObjOperands::FixedI32(vec![2, 0]));
    assert!(!host.state.portraits[&2].visible);

    // Empty-name clear on CpkSsb clears both static and Live2D portraits.
    let _ = IrOp::LoadSpriteByName {
        slot: u16::MAX,
        name: String::new(),
    };
    host.on_load_sprite_by_name(u16::MAX, "");
    assert!(host.state.portraits.is_empty());
    assert!(host.state.live2d_portraits.is_empty());
    let _ = std::fs::remove_dir_all(&root);
}
