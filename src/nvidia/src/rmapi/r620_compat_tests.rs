use super::r620_compat::*;

fn w(b: &mut [u8], off: usize, v: u32) {
    b[off..off + 4].copy_from_slice(&v.to_le_bytes());
}

fn r(b: &[u8], off: usize) -> u32 {
    u32::from_le_bytes(b[off..off + 4].try_into().unwrap())
}

#[test]
fn layout_sizes_match_the_headers() {
    // 580: union { ascii[64]; unicode[64] u16 } ; 620: ascii[64] only
    assert_eq!(NAME_STRING_580_BYTES, 132);
    assert_eq!(NAME_STRING_620_BYTES, 68);
    // NV2080_CTRL_GPU_INFO_MAX_LIST_SIZE 0x46 / 0x49, 8-byte entries
    assert_eq!(INFO_V2_580_BYTES, 564);
    assert_eq!(INFO_V2_620_BYTES, 588);
    // the sizes nvdriver's 620 control table already accepts (server::r620_resized_control)
    assert_eq!(
        crate::rmapi::server::r620_resized_control(CMD_GPU_GET_NAME_STRING),
        Some(NAME_STRING_620_BYTES as u32)
    );
    assert_eq!(
        crate::rmapi::server::r620_resized_control(CMD_GPU_GET_INFO_V2),
        Some(INFO_V2_620_BYTES as u32)
    );
}

#[test]
fn name_string_round_trip() {
    let mut p620 = [0xaau8; NAME_STRING_620_BYTES];
    w(&mut p620, 0, 0x1234); // 620 ignores the flags; they stay as sent
    let mut p580 = [0x55u8; NAME_STRING_580_BYTES];
    assert!(name_string_to_580(&p620, &mut p580));
    assert_eq!(r(&p580, 0), 0, "ASCII");
    assert!(p580[4..].iter().all(|&b| b == 0));

    let name = b"NVIDIA GeForce RTX 4060 Laptop GPU";
    p580[4..4 + name.len()].copy_from_slice(name);
    p580[4 + 64..].fill(0x77); // the unicode half of the union must not leak into 620's buffer
    assert!(name_string_from_580(&p580, &mut p620));
    assert_eq!(r(&p620, 0), 0x1234);
    assert_eq!(&p620[4..4 + name.len()], name);
    assert!(p620[4 + name.len()..].iter().all(|&b| b == 0));
}

#[test]
fn name_string_rejects_other_sizes() {
    let mut p580 = [0u8; NAME_STRING_580_BYTES];
    assert!(!name_string_to_580(&[0u8; 132], &mut p580));
    assert!(!name_string_from_580(&p580, &mut [0u8; 132]));
}

fn info(entries: &[u32]) -> [u8; INFO_V2_620_BYTES] {
    let mut p = [0u8; INFO_V2_620_BYTES];
    w(&mut p, 0, entries.len() as u32);
    for (i, &e) in entries.iter().enumerate() {
        w(&mut p, 4 + 8 * i, e);
        w(&mut p, 8 + 8 * i, 0xdead_beef);
    }
    p
}

#[test]
fn info_v2_checks_follow_get_gpu_infos() {
    assert_eq!(info_v2_check_620(&[0u8; INFO_V2_580_BYTES]), Err(0x1f));
    assert_eq!(info_v2_check_620(&info(&[])), Err(0x1f), "size 0");
    let mut p = info(&[0]);
    w(&mut p, 0, 0x4a);
    assert_eq!(info_v2_check_620(&p), Err(0x1f), "size above 0x49");
    assert_eq!(info_v2_check_620(&info(&[0x49])), Err(0x1f), "index 0x49");
    assert_eq!(info_v2_check_620(&info(&[0x48])), Ok(1));
    // bits 30:24 are not part of the index
    assert_eq!(info_v2_check_620(&info(&[0x1000_0000 | 0x02])), Ok(1));
}

#[test]
fn info_v2_local_values() {
    let li = LocalInfo {
        uptime_s: 42,
        cxl: false,
    };
    let mut p = info(&[0x1c, 0x43, 0x46, 0x47, 0x48]);
    let n = info_v2_check_620(&p).unwrap();
    assert_eq!(info_v2_answer_local(&mut p, n, &li), 0, "all local");
    assert_eq!(
        (r(&p, 8), r(&p, 16), r(&p, 24), r(&p, 32), r(&p, 40)),
        (42, 0, 0, 0, 0)
    );
    let cxl = LocalInfo {
        uptime_s: 0,
        cxl: true,
    };
    assert_eq!(info_local(0x48, &cxl), Some(1));
    assert_eq!(
        info_local(0x33, &cxl),
        None,
        "580's 4K_PAGE_ISOLATION goes to GSP-RM"
    );
    assert_eq!(info_local(0x02, &cxl), None);
}

#[test]
fn info_v2_split_and_merge_keep_order() {
    let li = LocalInfo {
        uptime_s: 7,
        cxl: false,
    };
    let mut p = info(&[0x02, 0x1c, 0x03, 0x48, 0x1000_0000 | 0x05]);
    let n = info_v2_check_620(&p).unwrap();
    assert_eq!(info_v2_answer_local(&mut p, n, &li), 3);
    let mut q = [0u8; INFO_V2_580_BYTES];
    assert_eq!(info_v2_to_580(&p, n, &li, 0, &mut q), 3);
    assert_eq!(
        (r(&q, 0), r(&q, 4), r(&q, 12), r(&q, 20)),
        (3, 0x02, 0x03, 0x1000_0005)
    );
    assert!(q[28..].iter().all(|&b| b == 0), "unused 580 entries zeroed");
    // GSP-RM's answers
    w(&mut q, 8, 100);
    w(&mut q, 16, 200);
    w(&mut q, 24, 300);
    info_v2_from_580(&q, &mut p, n, &li, 0);
    assert_eq!(
        (r(&p, 8), r(&p, 16), r(&p, 24), r(&p, 32), r(&p, 40)),
        (100, 7, 200, 0, 300)
    );
    assert_eq!(r(&p, 0), 5, "list size unchanged");
}

#[test]
fn info_v2_more_entries_than_one_580_request() {
    let li = LocalInfo::default();
    // 73 entries, all for GSP-RM: one full 580 request (70), then the remaining 3
    let entries = [0x02u32; INFO_MAX_620];
    let mut p = info(&entries);
    let n = info_v2_check_620(&p).unwrap();
    assert_eq!(info_v2_answer_local(&mut p, n, &li), INFO_MAX_620);
    let mut q = [0u8; INFO_V2_580_BYTES];
    let mut done = 0;
    let mut rounds = 0;
    while done < INFO_MAX_620 {
        let k = info_v2_to_580(&p, n, &li, done, &mut q);
        assert!(k > 0);
        for j in 0..k {
            w(&mut q, 8 + 8 * j, (done + j) as u32);
        }
        info_v2_from_580(&q, &mut p, n, &li, done);
        done += k;
        rounds += 1;
    }
    assert_eq!(rounds, 2);
    for i in 0..INFO_MAX_620 {
        assert_eq!(r(&p, 8 + 8 * i), i as u32);
    }
}
