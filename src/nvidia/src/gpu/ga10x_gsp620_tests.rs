extern crate std;

use super::vectors as v;
use super::*;
use crate::gpu::gsp_boot::GspFwWprMeta;
use std::vec;

#[test]
fn registers_match_dev_gsp() {
    assert_eq!(u64::from(REG_CMDQ_HEAD), v::REG_QUEUE_HEAD0);
    assert_eq!(u64::from(REG_CMDQ_TAIL), v::REG_QUEUE_TAIL0);
    assert_eq!(u64::from(REG_STATQ_HEAD), v::REG_MSGQ_HEAD0);
    assert_eq!(u64::from(REG_STATQ_TAIL), v::REG_MSGQ_TAIL0);
}

#[test]
fn msgq_constants_match_headers() {
    assert_eq!(u64::from(MSGQ_VERSION_MAJOR), v::MSGQ_VERSION_MAJOR);
    assert_eq!(u64::from(MSGQ_VERSION_MINOR), v::MSGQ_VERSION_MINOR);
    assert_eq!(u64::from(MSGQ_TX_HEADER_BYTES), v::MSGQ_TX_HEADER_SIZE);
    assert_eq!(u64::from(MSGQ_MSG_SIZE_MIN), v::MSGQ_MSG_SIZE_MIN);
    assert_eq!(u64::from(MSGQ_META_MIN_ALIGN), v::MSGQ_META_MIN_ALIGN);
    assert_eq!(u64::from(MSGQ_META_MAX_ALIGN), v::MSGQ_META_MAX_ALIGN);
    let h = MsgqTxHeader {
        version_major: 0x1122,
        version_minor: 0x3344,
        size: 0x5566_7788,
        msg_size: 0x99aa_bbcc,
        msg_count: 0xddee_ff01,
        entry_off: 0x0203_0405,
    };
    let mut b = [0xffu8; 32];
    h.write(&mut b).unwrap();
    let at = |o: u64| o as usize;
    assert_eq!(rd16(&b, at(v::MSGQ_TX_OFF_VERSION_MAJOR)).unwrap(), 0x1122);
    assert_eq!(rd16(&b, at(v::MSGQ_TX_OFF_VERSION_MINOR)).unwrap(), 0x3344);
    assert_eq!(rd32(&b, at(v::MSGQ_TX_OFF_SIZE)).unwrap(), 0x5566_7788);
    assert_eq!(rd32(&b, at(v::MSGQ_TX_OFF_MSG_SIZE)).unwrap(), 0x99aa_bbcc);
    assert_eq!(rd32(&b, at(v::MSGQ_TX_OFF_MSG_COUNT)).unwrap(), 0xddee_ff01);
    assert_eq!(rd32(&b, at(v::MSGQ_TX_OFF_ENTRY_OFF)).unwrap(), 0x0203_0405);
    assert!(
        b[20..].iter().all(|&x| x == 0),
        "reserved bytes are cleared"
    );
    assert_eq!(MsgqTxHeader::read(&b).unwrap(), h);
}

#[test]
fn tx_create_matches_nvidia() {
    for &(size, msg_size, hdr_align, entry_align, ret, count, entry_off) in v::MSGQ_CREATE {
        let got = MsgqTxHeader::create(size, msg_size, hdr_align, entry_align);
        match got {
            Some(h) => {
                assert_eq!(ret, 0, "{size:#x} {msg_size:#x} {hdr_align} {entry_align}");
                assert_eq!((h.msg_count, h.entry_off), (count, entry_off));
                assert_eq!(
                    (h.version_major, h.version_minor, h.size, h.msg_size),
                    (2, 0, size, msg_size)
                );
            }
            None => assert_eq!(ret, -1, "{size:#x} {msg_size:#x} {hdr_align} {entry_align}"),
        }
    }
}

#[test]
fn rx_link_matches_nvidia() {
    for &(size, msg_size, entry_off, version_major, msg_count, ret) in v::MSGQ_LINK {
        let their = MsgqTxHeader {
            version_major,
            version_minor: 0,
            size,
            msg_size,
            msg_count,
            entry_off,
        };
        let got = rx_link(&their, 0x8000, 0x1000).map_or_else(|e| e as i32, |()| 0);
        assert_eq!(got, ret, "{their:?}");
    }
    let h = MsgqTxHeader::create(0x8000, 0x1000, 4, 12).unwrap();
    assert_eq!(rx_link(&h, 0x8000, 15), Err(RxLinkError::MsgSizeTooSmall));
    assert_eq!(
        rx_link(&h, 0x8000, 0x8001),
        Err(RxLinkError::MsgSizeTooLarge)
    );
}

/// Replays every call of the msgq.c trace on `TxRing`: return value, register reads, register write, state.
#[test]
fn tx_ring_replays_msgq_c() {
    let mut ring = TxRing::new(7);
    let mut wraps = 0;
    for (i, &(op, n, reg, ret, reads, wrote, wp, rp, free)) in v::MSGQ_TX.iter().enumerate() {
        let mut nreads = 0u8;
        let mut read = || {
            nreads += 1;
            reg
        };
        let (got, write): (i64, i64) = match op {
            3 => {
                ring = TxRing {
                    msg_count: 7,
                    write_ptr: reg,
                    read_ptr: reg,
                    free: 7,
                };
                (0, -1)
            }
            0 => (i64::from(ring.update_free(read())), -1),
            1 => (ring.write_slot(n, read).map_or(-1, i64::from), -1),
            2 => match ring.submit(n, read) {
                Some(head) => (0, i64::from(head)),
                None => (-1, -1),
            },
            _ => unreachable!(),
        };
        assert_eq!(
            (got, nreads, write),
            (ret, reads, wrote),
            "row {i}: op {op} n {n} reg {reg:#x}"
        );
        assert_eq!(
            (ring.write_ptr, ring.read_ptr, ring.free),
            (wp, rp, free),
            "row {i}"
        );
        wraps += usize::from(wp < 8 && op == 2 && ret == 0 && i > 0);
    }
    assert!(wraps > 0, "the trace crosses 2^32");
}

#[test]
fn rx_ring_replays_msgq_c() {
    let mut ring = RxRing::new(7);
    let mut got_slots = 0;
    for (i, &(op, n, reg, ret, reads, wrote, wp, rp, avail)) in v::MSGQ_RX.iter().enumerate() {
        let mut nreads = 0u8;
        let mut read = || {
            nreads += 1;
            reg
        };
        let (got, write): (i64, i64) = match op {
            3 => {
                ring = RxRing {
                    msg_count: 7,
                    write_ptr: reg,
                    read_ptr: reg,
                    avail: 0,
                };
                (0, -1)
            }
            0 => (i64::from(ring.update_avail(read())), -1),
            1 => (ring.read_slot(n, read).map_or(-1, i64::from), -1),
            2 => match ring.consume(n, read) {
                Some(tail) => (0, i64::from(tail)),
                None => (-1, -1),
            },
            _ => unreachable!(),
        };
        assert_eq!(
            (got, nreads, write),
            (ret, reads, wrote),
            "row {i}: op {op} n {n} reg {reg:#x}"
        );
        assert_eq!(
            (ring.write_ptr, ring.read_ptr, ring.avail),
            (wp, rp, avail),
            "row {i}"
        );
        got_slots += usize::from(op == 1 && ret >= 0);
    }
    assert!(got_slots > 50);
}

#[test]
fn queue_layout_matches_get_msg_queue_params() {
    let l = QueueLayout::silicon();
    // (0x40000 + 0x80000) / 4 KiB = 192 pages, + 1 page of PTEs.
    assert_eq!(l.pte_count, 193);
    assert_eq!(l.page_table_bytes, 0x1000);
    assert_eq!(l.cmdq_offset(), 0x1000);
    assert_eq!(l.statq_offset(), 0x4_1000);
    assert_eq!(l.total_bytes(), 0xc_1000);
    let cmd = MsgqTxHeader::command_queue(&l).unwrap();
    assert_eq!(
        (cmd.size, cmd.msg_size, cmd.entry_off, cmd.msg_count),
        (0x4_0000, 0x1000, 0x1000, 63)
    );
    // The header GSP-RM writes for the status queue passes our link check.
    let stat = MsgqTxHeader::create(
        l.statq_bytes as u32,
        ELEMENT_SIZE_MIN,
        QUEUE_HEADER_ALIGN,
        QUEUE_ELEMENT_ALIGN,
    )
    .unwrap();
    assert_eq!(stat.msg_count, 127);
    assert_eq!(
        rx_link(&stat, l.statq_bytes as u32, ELEMENT_SIZE_MIN),
        Ok(())
    );
    // Bigger queues: one more PTE page once the PTEs pass 512.
    let big = QueueLayout::new(0x40_0000, 0x80_0000).unwrap();
    assert_eq!(big.pte_count, 3072 + 6);
    assert_eq!(big.page_table_bytes, 0x7000);
    assert_eq!(QueueLayout::new(0x4_0800, 0x8_0000), Err(Error::BadLayout));

    let mut shm = vec![0u8; l.page_table_bytes as usize];
    l.write_page_table(&mut shm, 0x1_2340_0000).unwrap();
    assert_eq!(rd64(&shm, 0), 0x1_2340_0000);
    assert_eq!(rd64(&shm, 192 * 8), 0x1_2340_0000 + 192 * 0x1000);
}

fn rd64(b: &[u8], o: usize) -> u64 {
    crate::gpu::ga10x_gsp::rd64(b, o).unwrap()
}

#[test]
fn element_layout_matches_headers() {
    assert_eq!(u64::from(ELEMENT_HDR_BYTES), v::ELEM_SIZE_NO_ENCRYPTION);
    // With Confidential Computing a 16-byte tag sits before nvdmPayloadSize; not used on GeForce.
    assert_eq!(v::ELEM_SIZE_WITH_ENCRYPTION, 40);
    assert_eq!(v::ELEM_OFF_MCTP_MAGIC, 0);
    assert_eq!(v::ELEM_OFF_MCTP_PAYLOAD_SIZE, 4);
    assert_eq!(v::ELEM_OFF_MCTP_HEADER, 8);
    assert_eq!(v::ELEM_OFF_NVDM_HEADER, 12);
    assert_eq!(v::ELEM_OFF_NOENC_NVDM_PAYLOAD_SIZE, 16);
    assert_eq!(v::ELEM_OFF_NOENC_RESERVED, 20);
    assert_eq!(v::ELEM_OFF_NOENC_PAYLOAD, u64::from(ELEMENT_HDR_BYTES));
    assert_eq!(u64::from(MCTP_MAGIC), v::MCTP_MAGIC);
    assert_eq!(u64::from(MCTP_MAGIC_SEEN), v::MCTP_MAGIC_SEEN);
    assert_eq!(
        u64::from(mctp_transport_header(true, true, 0, 0, 0)),
        v::MCTP_TRANSPORT_SINGLE
    );
    assert_eq!(
        u64::from(mctp_nvdm_header(NVDM_TYPE_RM_RPC)),
        v::MCTP_NVDM_RM_RPC
    );
    assert_eq!(
        u64::from(mctp_nvdm_header(NVDM_TYPE_GMCAPI)),
        v::MCTP_NVDM_GMCAPI
    );
    assert_eq!(u64::from(NVDM_TYPE_RM_RPC), v::NVDM_TYPE_RM_RPC);
    assert_eq!(u64::from(NVDM_TYPE_GMCAPI), v::NVDM_TYPE_GMCAPI);
    assert_eq!(u64::from(MCTP_VENDOR_ID_NV), v::MCTP_VENDOR_ID_NV);
}

#[test]
fn frame_and_parse_round_trip() {
    let mut buf = vec![0u8; ELEMENT_SIZE_MAX as usize];
    for (len, elements) in [(0usize, 1u32), (4072, 1), (4073, 2), (MAX_PAYLOAD, 16)] {
        for (i, b) in buf[24..24 + len].iter_mut().enumerate() {
            *b = i as u8;
        }
        assert_eq!(
            frame_element(&mut buf, NVDM_TYPE_RM_RPC, len).unwrap(),
            elements,
            "{len}"
        );
        assert_eq!(rd32(&buf, 0).unwrap(), MCTP_MAGIC);
        assert_eq!(rd32(&buf, 4).unwrap(), 24 + len as u32);
        assert_eq!(rd32(&buf, 8).unwrap(), 0xc000_0001);
        assert_eq!(rd32(&buf, 12).unwrap(), 0x2510_de7e);
        assert_eq!(rd32(&buf, 16).unwrap(), len as u32);
        assert_eq!(rd32(&buf, 20).unwrap(), 0);
        let r = parse_received(&buf).unwrap();
        assert_eq!(
            r,
            Received {
                nvdm_type: NVDM_TYPE_RM_RPC,
                stale: false,
                payload_len: len as u32,
                elements
            }
        );
    }
    assert_eq!(
        frame_element(&mut buf, NVDM_TYPE_RM_RPC, MAX_PAYLOAD + 1),
        Err(Error::BadLayout)
    );
    // The buffer must hold every entry of the record.
    assert_eq!(
        frame_element(&mut buf[..0x1000], NVDM_TYPE_RM_RPC, 4073),
        Err(Error::Truncated)
    );
}

#[test]
fn receive_checks_follow_nvidia_order() {
    let mut buf = vec![0u8; 0x2000];
    frame_element(&mut buf, NVDM_TYPE_GMCAPI, 100).unwrap();
    assert_eq!(parse_received(&buf).unwrap().nvdm_type, NVDM_TYPE_GMCAPI);

    let mut seen = buf.clone();
    wr32(&mut seen, 0, MCTP_MAGIC_SEEN).unwrap();
    assert!(parse_received(&seen).unwrap().stale);

    // Length first: a bad length wins over a bad magic.
    let mut b = buf.clone();
    wr32(&mut b, 0, 0).unwrap();
    wr32(&mut b, 4, 23).unwrap();
    assert_eq!(parse_received(&b), Err(Error::BadLayout));
    wr32(&mut b, 4, 0x1_0001).unwrap();
    assert_eq!(received_elements(&b), Err(Error::BadLayout));
    wr32(&mut b, 4, 0x1_0000).unwrap();
    assert_eq!(received_elements(&b), Ok(16));

    // MCTP version, then vendor, then magic.
    let mut b = buf.clone();
    wr32(&mut b, 0, 0).unwrap();
    wr32(&mut b, 8, 0xc000_0002).unwrap();
    assert_eq!(parse_received(&b), Err(Error::Unsupported));
    let mut b = buf.clone();
    wr32(&mut b, 12, 0x2516_477e).unwrap(); // IANA vendor id
    assert_eq!(parse_received(&b), Err(Error::Unsupported));
    let mut b = buf.clone();
    wr32(&mut b, 0, 0x5450_434d).unwrap();
    assert_eq!(parse_received(&b), Err(Error::BadMagic));
}

#[test]
fn gsp_args_match_gsp_init_args_h() {
    assert_eq!(GSP_ARGS_BYTES as u64, v::GSP_ARGS_SIZE);
    assert_eq!(u64::from(GSP_ARGS_MAGIC), v::GSP_ARGS_MAGIC);
    assert_eq!(
        GSP_ARGS_FLAG_IN_PM_TRANSITION,
        v::GSP_ARGS_FLAG_IN_PM_TRANSITION
    );
    assert_eq!(GSP_ARGS_FLAG_STACK_IN_DMEM, v::GSP_ARGS_FLAG_STACK_IN_DMEM);
    assert_eq!(OFF_MQ as u64, v::GSP_ARGS_OFF_MQ);
    assert_eq!(OFF_SR as u64, v::GSP_ARGS_OFF_SR);
    assert_eq!(OFF_GPU_INSTANCE as u64, v::GSP_ARGS_OFF_GPU_INSTANCE);
    assert_eq!(OFF_PROFILER as u64, v::GSP_ARGS_OFF_PROFILER);
    assert_eq!(OFF_SYSMEM_HEAP as u64, v::GSP_ARGS_OFF_SYSMEM_HEAP);
    assert_eq!(OFF_STATE_MONITOR as u64, v::GSP_ARGS_OFF_STATE_MONITOR);
    assert_eq!(OFF_BINDATA as u64, v::GSP_ARGS_OFF_BINDATA);
    assert_eq!(v::GSP_ARGS_OFF_CTXSW_DUMP, 184);
    assert_eq!(v::GSP_ARGS_OFF_CTXSW_DUMP + 16, v::GSP_ARGS_SIZE);
    assert_eq!(v::MQ_ARGS_SIZE, 64);
    assert_eq!(v::SR_ARGS_SIZE, 16);

    let l = QueueLayout::silicon();
    let a = GspArgs {
        shared_mem: 0x1_0000_0000,
        gpu_instance: 3,
        paging_config: 0,
        bindata_radix3: 0x2_0000_0000,
        bindata_size: 56_000_000,
        profiler: (0, 0),
        state_monitor: (0x3_0000_0000, 0x1000),
    };
    let mut b = vec![0xa5u8; 0x1000];
    write_gsp_args(&mut b, &l, &a).unwrap();
    let mq = v::GSP_ARGS_OFF_MQ as usize;
    let r64 = |o: u64| rd64(&b, o as usize);
    let r32 = |o: u64| u64::from(rd32(&b, o as usize).unwrap());
    assert_eq!(r32(v::GSP_ARGS_OFF_MAGIC), v::GSP_ARGS_MAGIC);
    assert_eq!(
        u64::from(rd16(&b, v::GSP_ARGS_OFF_SIZE as usize).unwrap()),
        v::GSP_ARGS_SIZE
    );
    assert_eq!(r64(v::GSP_ARGS_OFF_FLAGS), v::GSP_ARGS_FLAG_STACK_IN_DMEM);
    let m = |o: u64| mq as u64 + o;
    assert_eq!(r64(m(v::MQ_ARGS_OFF_FLAGS)), 0);
    assert_eq!(r64(m(v::MQ_ARGS_OFF_SHARED_MEM)), 0x1_0000_0000);
    assert_eq!(r64(m(v::MQ_ARGS_OFF_CMDQ)), 0x1000);
    assert_eq!(r64(m(v::MQ_ARGS_OFF_STATQ)), 0x4_1000);
    assert_eq!(r32(m(v::MQ_ARGS_OFF_ELEM_HDR_SIZE)), 24);
    assert_eq!(r32(m(v::MQ_ARGS_OFF_ELEM_SIZE_MIN)), 0x1000);
    assert_eq!(r32(m(v::MQ_ARGS_OFF_ELEM_SIZE_MAX)), 0x1_0000);
    assert_eq!(r32(m(v::MQ_ARGS_OFF_HDR_ALIGN)), 4);
    assert_eq!(r32(m(v::MQ_ARGS_OFF_ELEM_ALIGN)), 12);
    assert_eq!(r32(m(v::MQ_ARGS_OFF_PTE_COUNT)), 193);
    assert_eq!(r32(v::GSP_ARGS_OFF_GPU_INSTANCE), 3);
    assert_eq!(r64(v::GSP_ARGS_OFF_STATE_MONITOR), 0x3_0000_0000);
    assert_eq!(r64(v::GSP_ARGS_OFF_STATE_MONITOR + 8), 0x1000);
    assert_eq!(r64(v::GSP_ARGS_OFF_BINDATA), 0x2_0000_0000);
    assert_eq!(r64(v::GSP_ARGS_OFF_BINDATA + 8), 56_000_000);
    // Everything else in the structure is zero; nothing past it is touched.
    for (o, len) in [
        (v::GSP_ARGS_OFF_SR, 20),
        (v::GSP_ARGS_OFF_PROFILER, 32),
        (v::GSP_ARGS_OFF_VBIOS_OVERRIDE, 32),
    ] {
        assert!(
            b[o as usize..(o + len) as usize].iter().all(|&x| x == 0),
            "{o:#x}"
        );
    }
    assert!(b[GSP_ARGS_BYTES..].iter().all(|&x| x == 0xa5));

    // RmGspPagingConfig with RM_STACK paging keeps the stack out of DMEM.
    let paged = GspArgs {
        paging_config: PAGING_CONFIG_RM_STACK,
        ..a
    };
    write_gsp_args(&mut b, &l, &paged).unwrap();
    assert_eq!(rd64(&b, 8), 0);
}

#[test]
fn heap_size_matches_calculate_fw_heap_size() {
    assert_eq!(HEAP_OS_CARVEOUT, v::HEAP_OS_SIZE_LIBOS3_BAREMETAL);
    assert_eq!(HEAP_BASE_SIZE, v::HEAP_BASE_RM_SIZE_TU10X);
    assert_eq!(HEAP_SIZE_PER_GB, v::HEAP_SIZE_PER_GB);
    assert_eq!(HEAP_CLIENT_ALLOC, v::HEAP_CLIENT_ALLOC_SIZE);
    assert_eq!(HEAP_UCODE_RECLAIM, v::HEAP_UCODE_RECLAIM_GA10X);
    assert_eq!(HEAP_MIN_MB, v::HEAP_LIBOS3_BAREMETAL_MIN_MB);
    assert_eq!(HEAP_MAX_MB, v::HEAP_LIBOS3_BAREMETAL_MAX_MB);
    // RTX 4060 Laptop: 8 GiB -> 7 + 8 + 1 + 96 + 55 MiB.
    assert_eq!(fw_heap_size(8 << 30), 167 << 20);
    assert_eq!(fw_heap_size((8 << 30) - (64 << 20)), 167 << 20);
    // 24 GiB: 96 KiB * 24 = 2.25 MiB -> 3 MiB.
    assert_eq!(fw_heap_size(24 << 30), 169 << 20);
    // The maximum applies past ~1 TiB.
    assert_eq!(fw_heap_size(2 << 40), 265 << 20);
}

#[test]
fn ucodes_header_and_wpr_meta_v1() {
    assert_eq!(v::UCODES_MAGIC, UCODES_MAGIC);
    assert_eq!(UCODES_MAGIC, u64::from_le_bytes(*b"NVUCODES"));
    assert_eq!(v::UCODES_VERSION, 1);
    assert_eq!(
        (
            v::UCODES_HEADER_SIZE,
            v::UCODES_OFF_NUM_ENTRIES,
            v::UCODES_OFF_FINGERPRINT
        ),
        (24, 12, 16)
    );
    // The header of the 620.73.04 ucodes_ga10x.bin (reports/r620-gsp-ada/PLAN.md, M0).
    let mut bin = [0u8; 24];
    bin[..8].copy_from_slice(b"NVUCODES");
    bin[8..12].copy_from_slice(&1u32.to_le_bytes());
    bin[12..16].copy_from_slice(&1223u32.to_le_bytes());
    bin[16..24].copy_from_slice(&0x1d25_8e32_fe00_3951u64.to_le_bytes());
    assert_eq!(ucodes_header(&bin), Some((1, 1223, 0x1d25_8e32_fe00_3951)));
    assert_eq!(ucodes_header(&bin[..20]), None);
    bin[0] = b'X';
    assert_eq!(ucodes_header(&bin), None);
    assert_eq!(v::WPR_META_V1_SIZE, 256);
    assert_eq!(v::WPR_ALIGNMENT, 0x2_0000);
    let mut m = GspFwWprMeta::zeroed();
    m.gsp_fw_heap_size = 0x1122_3344_5566_7788;
    m.gsp_fw_heap_vf_partition_count = 0x5a;
    set_paging_config(&mut m, 0xbeef);
    let mut out = [0u8; 256];
    assert_eq!(m.write_le_bytes(&mut out), Some(256));
    let o = v::WPR_META_V1_OFF_PAGING_CONFIG as usize;
    assert_eq!(u16::from_le_bytes([out[o], out[o + 1]]), 0xbeef);
    assert_eq!(out[v::WPR_META_V1_OFF_VF_PARTITION_COUNT as usize], 0x5a);
    assert_eq!(
        rd64(&out, v::WPR_META_V1_OFF_HEAP_SIZE as usize),
        0x1122_3344_5566_7788
    );
    assert_eq!(v::WPR_META_V1_OFF_VERIFIED, 0xf8);
}

#[test]
fn wpr2_layout_with_620_heap() {
    use crate::gpu::ga10x_gsp::fb_layout;
    // 8 GiB AD107; boot and ELF sizes of the 620 bootloader / gsp_ga10x.bin order of magnitude.
    let mut a = fb_layout(8188, 0).unwrap();
    let mut b = a;
    a.place_wpr2(0x1_0000, 0x400_0000, false).unwrap();
    b.place_wpr2_with_heap(0x1_0000, 0x400_0000, fw_heap_size(8188 << 20))
        .unwrap();
    // Same placement above the heap; the 620 heap is 7 + 8 + 1 + 96 + 55 = 167 MiB,
    // 580's 22 + 8 + 1 + 96 = 127 MiB.
    assert_eq!((a.boot_addr, a.elf_addr), (b.boot_addr, b.elf_addr));
    assert_eq!(a.heap_size, 127 << 20);
    assert_eq!(b.heap_size, 167 << 20);
    assert_eq!(a.heap_addr - b.heap_addr, 40 << 20);
    assert_eq!(b.nonwpr_addr + b.nonwpr_size, b.wpr2_addr);
    assert!(b.wpr2_addr <= b.heap_addr);
}
