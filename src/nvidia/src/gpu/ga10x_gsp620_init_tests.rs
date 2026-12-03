extern crate std;

use super::vectors as v;
use super::*;
use std::vec;
use std::vec::Vec;

fn bus(x: &[u64; 5]) -> BusInfo {
    BusInfo {
        device_id: x[0] as u16,
        vendor_id: x[1] as u16,
        subdevice_id: x[2] as u16,
        subvendor_id: x[3] as u16,
        revision_id: x[4] as u8,
    }
}

fn mux_rows(s: &v::Scn) -> Vec<MuxRow> {
    let el = |i: usize, k: usize| MuxElement {
        acpi_id: s.mux[i * 9 + k * 3] as u32,
        mode: s.mux[i * 9 + k * 3 + 1] as u32,
        status: s.mux[i * 9 + k * 3 + 2] as u32,
    };
    (0..s.mux_len as usize)
        .map(|i| MuxRow {
            mode: el(i, 0),
            part: el(i, 1),
            state: el(i, 2),
        })
        .collect()
}

/// The stand-in RM state of tools/oracle_ga10x_gsp620_init.c, as `SystemInfo`.
fn system_info<'a>(s: &'a v::Scn, dod: &'a [u32], mux: &'a [MuxRow]) -> SystemInfo<'a> {
    let on = |x: u64| x != 0;
    SystemInfo {
        pci_device_id: s.dev as u32,
        pci_sub_device_id: s.subdev as u32,
        pci_revision_id: s.rev as u32,
        gpu_phys_addr: s.phys,
        nv_domain_bus_device_func: s.dbdf,
        oor_arch: s.oor_arch as u8,
        bif: on(s.has_bif).then(|| Bif {
            pci_config_mirror_base: if on(s.mirror_ok) {
                s.mirror_base as u32
            } else {
                0
            },
            pci_config_mirror_size: if on(s.mirror_ok) {
                s.mirror_size as u32
            } else {
                0
            },
            mnoc_available: on(s.mnoc),
            flr_supported: on(s.flr),
            power_control_present: on(s.ppc_present),
            bar0_64b_supported: on(s.bar0_64b),
            chipset_l1ss_enable: s.l1ss as u32,
            power_control_value: s.ppc_value as u32,
            pf0_device_control2: s.devctl2 as u32,
            link_cap: s.linkcap as u32,
            atomics_op_mask: s.atomics_op,
            atomics_cpl_dev_cap_mask: s.atomics_cpl as u32,
        }),
        sim_access_buf: on(s.sim).then_some(s.sim_addr),
        notify_op_surf: on(s.has_notify).then_some(s.notify_addr),
        console_mem_size: s.console,
        max_user_va: s.max_user_va,
        core_logic: on(s.has_cl).then(|| CoreLogic {
            pdb_properties: s.cl_props,
            chipset_id: s.chipset_id as u32,
            fhb: bus(&s.fhb),
            chipset: bus(&s.cs),
        }),
        host_page_size: s.page_size,
        acpi: on(s.acpi_valid).then_some(Acpi {
            dod_status: s.dod_status as u32,
            dod_ids: dod,
            jt_status: s.jt_status as u32,
            jt_caps: s.jt_caps as u32,
            jt_rev_id: s.jt_rev as u16,
            jt_sbios_caps: on(s.jt_sbios & 0xff),
            mux,
            caps_status: s.caps_status as u32,
            optimus_caps: s.optimus_caps as u32,
        }),
        hypervisor_type: s.hyp_type as u32,
        virtual_config_bits: s.vcfg as u16,
        vf_total: s.vf_total as u32,
        vf_first_offset: s.vf_off as u32,
        vf_first_bar: s.vf_bar,
        vf_bar_64bit: [on(s.vf64[0]), on(s.vf64[1]), on(s.vf64[2])],
        sys_timer_offset_ns: s.timer_off,
        grid_csp: s.grid_csp as u32,
        pcie: PcieFlags {
            gpu_behind_bridge: on(s.behind_bridge),
            upstream_l0s_unsupported: on(s.l0s_unsup),
            upstream_l1_unsupported: on(s.l1_unsup),
            upstream_l1_por_supported: on(s.l1_por),
            upstream_l1_por_mobile_only: on(s.l1_por_mobile),
            is_cxl_device: on(s.cxl),
            upstream_address_valid: on(s.upstream_valid),
        },
        platform: PlatformFlags {
            system_has_mux: on(s.has_mux),
            is_passthru: on(s.passthru),
            is_primary: on(s.primary),
            is_grid_build: on(s.grid_supported),
            s0ix_support: on(s.s0ix),
            enable_dyn_gran_page_arrays: on(s.dyn_gran),
            reserve_zero_fb_addr_as_region: on(s.reserve_zero),
        },
        feature: FeatureFlags {
            unix_hdmi_frl_compliance: on(s.hdmi_frl),
            preserve_video_mem_allocs: on(s.preserve),
            tdisp_enabled: on(s.tdisp),
            tdr_event_supported: on(s.tdr),
            display: on(s.has_disp).then_some((on(s.stretch_vblank), on(s.window_mapped))),
            fsp_clock_boost: on(s.has_fsp).then_some(on(s.clock_boost)),
        },
        driver_name: DRIVER_NAME,
        driver_version: DRIVER_VERSION,
        driver_changelist: DRIVER_CHANGELIST,
        registry: s.reg,
    }
}

#[test]
fn system_info_matches_nvidia() {
    assert!(v::SCN.len() > 60);
    let mut outcomes = [0u32; 4];
    for (n, s) in v::SCN.iter().enumerate() {
        let dod: Vec<u32> = s.dod_ids[..(s.dod_len_bytes / 4) as usize]
            .iter()
            .map(|&x| x as u32)
            .collect();
        let mux = mux_rows(s);
        let si = system_info(s, &dod, &mux);
        let mut buf: Vec<u8> = vec![v::FILL; v::MAX_WORDS]
            .iter()
            .flat_map(|w| w.to_le_bytes())
            .collect();
        let (status, count) = encode_system_info(&si, &mut buf, s.limit as u32);
        assert_eq!(
            (status, count),
            (s.status, s.count),
            "scenario {n}: status, count"
        );
        let w: Vec<u64> = buf
            .chunks(8)
            .map(|c| u64::from_le_bytes(c.try_into().unwrap()))
            .collect();
        assert_eq!(&w[..s.out.len()], s.out, "scenario {n}: words");
        assert!(
            w[s.out.len()..].iter().all(|&x| x == v::FILL),
            "scenario {n}: wrote too far"
        );
        outcomes[match status {
            NV_OK => 0,
            NV_ERR_BUFFER_TOO_SMALL => 1,
            NV_ERR_INVALID_ARGUMENT => 2,
            _ => 3,
        }] += 1;
    }
    assert!(outcomes.iter().all(|&c| c > 0), "{outcomes:?}");
}

#[test]
fn stock_registry_table_encodes_as_nvidia_does() {
    // The table the 580 path sends today (ga10x_gsp::write_registry) is the laptop scenario's registry.
    let mut t = [0u8; 256];
    let n = crate::gpu::ga10x_gsp::write_registry(&mut t).unwrap();
    assert_eq!(&t[..n], v::SCN[0].reg);
}

#[test]
fn host_arch_mapping() {
    assert_eq!([0, 1, 2, 3, 4, 5, 6].map(host_arch), [1, 2, 3, 4, 5, 0, 0]);
}

mod gmcapi {
    use super::super::*;
    use crate::gpu::ga10x_gsp620::vectors as f;

    #[test]
    fn constants_match_headers() {
        assert_eq!(GMCAPI_HEADER_BYTES as u64, f::GMCAPI_HDR_SIZE);
        assert_eq!(GMCAPI_HEADER_BYTES as u64, f::GMCAPI_HDR_OFF_DATA);
        assert_eq!(
            [
                GMCAPI_OFF_COMMAND,
                GMCAPI_OFF_SIZE,
                GMCAPI_OFF_SEQUENCE,
                GMCAPI_OFF_MAX_OR_STATUS,
                GMCAPI_OFF_MAX_OR_STATUS
            ]
            .map(|x| x as u64),
            [
                f::GMCAPI_HDR_OFF_COMMAND,
                f::GMCAPI_HDR_OFF_SIZE,
                f::GMCAPI_HDR_OFF_SEQUENCE,
                f::GMCAPI_HDR_OFF_MAX_RESPONSE,
                f::GMCAPI_HDR_OFF_STATUS
            ]
        );
        assert_eq!(u64::from(GMCAPI_FLAGS_RESPONSE), f::GMCAPI_FLAGS_RESPONSE);
        assert_eq!(u64::from(GMCAPI_COMMAND_ID_MASK), f::GMCAPI_COMMAND_ID_MASK);
        let cmds = [
            (GMCAPI_CMD_GSP_INIT, f::GMCAPI_CMD_GSP_INIT),
            (
                GMCAPI_CMD_EXEC_GENERIC_BOOTLOADER,
                f::GMCAPI_CMD_EXEC_GENERIC_BOOTLOADER,
            ),
            (GMCAPI_CMD_EXEC_HS_BINARY, f::GMCAPI_CMD_EXEC_HS_BINARY),
            (GMCAPI_CMD_GSP_SUSPEND, f::GMCAPI_CMD_GSP_SUSPEND),
            (GMCAPI_CMD_GSP_RESUME_DONE, f::GMCAPI_CMD_GSP_RESUME_DONE),
            (GMCAPI_CMD_MMU_FAULT_QUEUED, f::GMCAPI_CMD_MMU_FAULT_QUEUED),
            (
                GMCAPI_CMD_GR_GET_GOLDEN_CTX_IMAGE_INFO,
                f::GMCAPI_CMD_GR_GET_GOLDEN_CTX_IMAGE_INFO,
            ),
            (
                GMCAPI_CMD_GR_COPY_GOLDEN_CTX_IMAGE,
                f::GMCAPI_CMD_GR_COPY_GOLDEN_CTX_IMAGE,
            ),
        ];
        for (ours, theirs) in cmds {
            assert_eq!(u64::from(ours), theirs);
        }
        assert_eq!(HS_PARAMS_BYTES as u64, f::HS_PARAMS_SIZE);
    }

    #[test]
    fn hs_params_offsets_match_rmgspseq() {
        let mut b = [0u8; HS_PARAMS_BYTES];
        let put = |b: &mut [u8], off: u64, v: u32| {
            b[off as usize..off as usize + 4].copy_from_slice(&v.to_le_bytes())
        };
        put(&mut b, f::HS_OFF_IMEM_PHYS, 0x1111_0000);
        put(&mut b, f::HS_OFF_IMEM_PHYS + 4, 0x1);
        put(&mut b, f::HS_OFF_DMEM_PHYS, 0x2222_0000);
        let fields = [
            f::HS_OFF_IMEM_VA,
            f::HS_OFF_IMEM_PA,
            f::HS_OFF_IMEM_SIZE,
            f::HS_OFF_DMEM_VA,
            f::HS_OFF_DMEM_PA,
            f::HS_OFF_DMEM_SIZE,
            f::HS_OFF_SIG_DMEM,
            f::HS_OFF_ENGINE_ID_MASK,
            f::HS_OFF_UCODE_ID,
        ];
        for (i, off) in fields.iter().enumerate() {
            put(&mut b, *off, 100 + i as u32);
        }
        let p = HsBinaryParams::read(&b).unwrap();
        assert_eq!(
            (p.imem_phys_addr, p.dmem_phys_addr),
            (0x1_1111_0000, 0x2222_0000)
        );
        assert_eq!(
            [
                p.imem_va,
                p.imem_pa,
                p.imem_size,
                p.dmem_va,
                p.dmem_pa,
                p.dmem_size,
                p.hs_sig_dmem_addr,
                p.engine_id_mask,
                p.ucode_id
            ],
            [100, 101, 102, 103, 104, 105, 106, 107, 108]
        );
        assert_eq!(HsBinaryParams::read(&b[..HS_PARAMS_BYTES - 0x10 + 3]), None);
    }

    #[test]
    fn request_header_and_response_matching() {
        let mut b = [0xffu8; 64];
        write_gmcapi_request(
            &mut b,
            GMCAPI_CMD_GSP_INIT,
            0x1_0000_0007,
            672,
            GSP_INIT_MAX_RESPONSE,
        )
        .unwrap();
        let h = GmcapiHeader::read(&b).unwrap();
        assert_eq!(
            h,
            GmcapiHeader {
                command: GMCAPI_CMD_GSP_INIT,
                size: 672,
                sequence: 0x1_0000_0007,
                status: 48 * 1024
            }
        );
        assert!(
            b[f::GMCAPI_HDR_OFF_RESERVED as usize..GMCAPI_HEADER_BYTES]
                .iter()
                .all(|&x| x == 0),
            "reserved must be zero"
        );
        assert!(b[40..].iter().all(|&x| x == 0xff), "payload untouched");

        let resp = GmcapiHeader {
            command: GMCAPI_CMD_GSP_INIT | GMCAPI_FLAGS_RESPONSE,
            size: 800,
            sequence: 7,
            status: 0,
        };
        assert!(resp.answers(GMCAPI_CMD_GSP_INIT, 7));
        assert!(!resp.answers(GMCAPI_CMD_GSP_INIT, 8));
        assert!(!resp.answers(0, 7));
        assert_eq!(resp.response(GSP_INIT_MAX_RESPONSE), Ok(800));
        assert_eq!(resp.response(799), Err(NV_ERR_GMCAPI_INTERNAL_RM_ERROR));
        assert_eq!(
            GmcapiHeader {
                status: 0x5b,
                ..resp
            }
            .response(4096),
            Err(0x5b)
        );
        // A u64 sequence past 32 bits never matches the recorded u32 (C integer promotion).
        assert!(!GmcapiHeader {
            sequence: 1 << 32 | 7,
            ..resp
        }
        .answers(GMCAPI_CMD_GSP_INIT, 7));
    }

    #[test]
    fn event_dispatch_checks() {
        assert_eq!(
            gmcapi_event(GMCAPI_CMD_EXEC_HS_BINARY, 0x50),
            Ok(GmcapiEvent::ExecHsBinary)
        );
        assert_eq!(
            gmcapi_event(GMCAPI_CMD_EXEC_HS_BINARY, 0x4f),
            Err(NV_ERR_GMCAPI_REQUEST_SIZE_TOO_SMALL)
        );
        assert_eq!(
            gmcapi_event(GMCAPI_CMD_GSP_RESUME_DONE, 8),
            Ok(GmcapiEvent::GspResumeDone)
        );
        assert_eq!(
            gmcapi_event(GMCAPI_CMD_MMU_FAULT_QUEUED, 0),
            Ok(GmcapiEvent::MmuFaultQueued)
        );
        assert_eq!(
            gmcapi_event(GMCAPI_CMD_EXEC_GENERIC_BOOTLOADER, 0x100),
            Err(NV_ERR_GMCAPI_INVALID_COMMAND_ID)
        );
        assert_eq!(
            gmcapi_event(GMCAPI_CMD_GSP_INIT, 0),
            Err(NV_ERR_GMCAPI_INVALID_COMMAND_ID)
        );
    }
}

mod static_info {
    extern crate std;
    use super::super::vectors as v;
    use super::super::*;
    use std::vec::Vec;

    fn words_to_bytes(w: &[u64]) -> Vec<u8> {
        w.iter().flat_map(|x| x.to_le_bytes()).collect()
    }

    /// The fields in tools/oracle_ga10x_gsp620_static.c's `dump` order.
    fn flatten(s: &StaticConfig) -> Vec<u64> {
        let mut o: Vec<u64> = Vec::new();
        let bytes = |o: &mut Vec<u64>, b: &[u8]| o.extend(b.iter().map(|&x| u64::from(x)));
        bytes(&mut o, &s.gid);
        o.push(s.board_id.into());
        bytes(&mut o, &s.chip_sku);
        bytes(&mut o, &s.chip_sku_mod);
        o.push(s.sku_config_version.into());
        bytes(&mut o, &s.project);
        bytes(&mut o, &s.project_sku);
        bytes(&mut o, &s.cdp);
        bytes(&mut o, &s.project_sku_mod);
        o.push(s.business_cycle.into());
        o.push(s.num_fb_regions.into());
        for r in s.fb_region.iter() {
            o.extend([r.base, r.limit, r.reserved, r.performance.into()]);
            o.extend(
                [
                    FB_REGION_IS_COMPRESSION_SUPPORTED,
                    FB_REGION_IS_ISO_SUPPORTED,
                    FB_REGION_IS_PROTECTED,
                ]
                .map(|b| u64::from(r.flag(b))),
            );
            o.push(r.tag.into());
        }
        o.push(s.pdi_valid.into());
        o.push(s.pdi);
        o.extend(s.sriov_bar_size);
        o.push(s.sriov_max_gfid.into());
        o.extend(s.engine_caps.map(u64::from));
        o.push(s.misc(MISC_IS_POISON_FUSE_ENABLED).into());
        o.push(s.fb_length);
        bytes(&mut o, &s.gpu_name);
        bytes(&mut o, &s.gpu_short_name);
        o.extend(
            [
                BRANDING_IS_QUADRO_GENERIC,
                BRANDING_IS_QUADRO_AD,
                BRANDING_IS_NVIDIA_NVS,
                BRANDING_IS_VGX,
                BRANDING_IS_GEFORCE_SMB,
                BRANDING_IS_TITAN,
                BRANDING_IS_TESLA,
                BRANDING_IS_MOBILE,
                BRANDING_IS_CMP_SKU,
            ]
            .map(|b| u64::from(s.branding(b))),
        );
        o.extend(
            [
                POWER_IS_GC6_RTD3_ALLOWED,
                POWER_IS_GC8_RTD3_ALLOWED,
                POWER_IS_GCOFF_RTD3_ALLOWED,
                POWER_IS_GCOFF_LEGACY_ALLOWED,
            ]
            .map(|b| u64::from(s.power(b))),
        );
        o.push(s.misc(MISC_IS_MIG_SUPPORTED).into());
        o.push(s.rtd3_gc6_total_board_power.into());
        o.push(s.rtd3_gc6_perst_delay.into());
        o.push(s.bar1_pde_base);
        o.push(s.bar2_pde_base);
        o.push(s.vbios_valid.into());
        o.extend(
            [
                s.vbios_sub_vendor,
                s.vbios_sub_device,
                s.vbios_revision,
                s.vbios_oem_revision,
            ]
            .map(u64::from),
        );
        o.extend(
            [
                MISC_IS_PAGE_RETIREMENT_SUPPORTED,
                MISC_IS_SPLIT_VAS_BETWEEN_SERVER_CLIENT_RM,
                MISC_IS_CL_ROOTPORT_NEEDS_NOSNOOP_WAR,
            ]
            .map(|b| u64::from(s.misc(b))),
        );
        o.extend([s.internal_client, s.internal_device, s.internal_subdevice].map(u64::from));
        o.extend(
            [
                MISC_IS_SELF_HOSTED,
                MISC_IS_ATS_SUPPORTED,
                MISC_IS_SYS_L2_CACHE_COHERENT,
                MISC_IS_GPU_UEFI,
                MISC_IS_EFI_INIT,
            ]
            .map(|b| u64::from(s.misc(b))),
        );
        o.extend(s.ecid);
        o.push(s.non_wpr_heap_offset);
        o.push(s.frts_offset);
        o.push(s.misc(MISC_IS_BUS_RESET_REQUIRED).into());
        o.push(s.chip_sub_rev.into());
        o.push(s.emulation_rev1.into());
        o.push(s.vmmu_segment_size);
        o.push(s.vgx_version.is_some().into());
        o.push(s.vgx_version.unwrap_or(0).into());
        o
    }

    fn decode(kv: &[u64]) -> (u32, StaticConfig) {
        let mut s = StaticConfig::new();
        let st = decode_static_info(&words_to_bytes(kv), kv.len() as u32, &mut s);
        (st, s)
    }

    #[test]
    fn constants_match_the_headers() {
        let key = |n: &str| v::SC_KEYS.iter().find(|k| k.0 == n).map(|k| k.1);
        let bit = |n: &str| v::SC_BITS.iter().find(|k| k.0 == n).map(|k| (k.1, k.2));
        for (n, c) in [
            ("SKU_BOARD_ID", SC_SKU_BOARD_ID),
            ("SKU_CONFIG_VERSION", SC_SKU_CONFIG_VERSION),
            ("SKU_BUSINESS_CYCLE", SC_SKU_BUSINESS_CYCLE),
            ("CHIP_SUB_REV", SC_CHIP_SUB_REV),
            ("EMULATION_REV1", SC_EMULATION_REV1),
            ("FB_REGION_COUNT", SC_FB_REGION_COUNT),
            ("FB_REGION_PERFORMANCE", SC_FB_REGION_PERFORMANCE),
            ("FB_REGION_FLAGS", SC_FB_REGION_FLAGS),
            ("FB_REGION_TAG", SC_FB_REGION_TAG),
            ("PDI", SC_PDI),
            ("GC6_RTD3_TOTAL_BOARD_POWER", SC_GC6_RTD3_TOTAL_BOARD_POWER),
            ("GC6_RTD3_PERST_DELAY", SC_GC6_RTD3_PERST_DELAY),
            ("VBIOS_SUB_VENDOR", SC_VBIOS_SUB_VENDOR),
            ("VBIOS_SUB_DEVICE", SC_VBIOS_SUB_DEVICE),
            ("VBIOS_REVISION", SC_VBIOS_REVISION),
            ("VBIOS_OEM_REVISION", SC_VBIOS_OEM_REVISION),
            ("SRIOV_MAX_GFID", SC_SRIOV_MAX_GFID),
            ("VGX_VERSION", SC_VGX_VERSION),
            ("INTERNAL_CLIENT_HANDLE", SC_INTERNAL_CLIENT_HANDLE),
            ("INTERNAL_DEVICE_HANDLE", SC_INTERNAL_DEVICE_HANDLE),
            ("INTERNAL_SUBDEVICE_HANDLE", SC_INTERNAL_SUBDEVICE_HANDLE),
            ("BRANDING", SC_BRANDING),
            ("MISC_FEATURES", SC_MISC_FEATURES),
            ("POWER_FEATURES", SC_POWER_FEATURES),
            ("FB_LENGTH", SC_FB_LENGTH),
            ("FB_REGION_BASE", SC_FB_REGION_BASE),
            ("FB_REGION_LIMIT", SC_FB_REGION_LIMIT),
            ("FB_REGION_RESERVED", SC_FB_REGION_RESERVED),
            ("BAR1_PDE_BASE", SC_BAR1_PDE_BASE),
            ("BAR2_PDE_BASE", SC_BAR2_PDE_BASE),
            ("ECID_INFO", SC_ECID_INFO),
            ("VMMU_SEGMENT_SIZE", SC_VMMU_SEGMENT_SIZE),
            (
                "WPR_LAYOUT_NON_WPR_HEAP_OFFSET",
                SC_WPR_LAYOUT_NON_WPR_HEAP_OFFSET,
            ),
            ("WPR_LAYOUT_FRTS_OFFSET", SC_WPR_LAYOUT_FRTS_OFFSET),
            ("ENGINE_MASK", SC_ENGINE_MASK),
            ("SRIOV_BAR0_SIZE", SC_SRIOV_BAR0_SIZE),
            ("SRIOV_BAR1_SIZE", SC_SRIOV_BAR1_SIZE),
            ("SRIOV_BAR2_SIZE", SC_SRIOV_BAR2_SIZE),
            ("GPU_NAME_STRING", SC_GPU_NAME_STRING),
            ("GPU_SHORT_NAME_STRING", SC_GPU_SHORT_NAME_STRING),
            ("GPU_GID_SHA1", SC_GPU_GID_SHA1),
            ("CHIP_SKU", SC_CHIP_SKU),
            ("CHIP_SKU_MODIFIER", SC_CHIP_SKU_MODIFIER),
            ("PROJECT", SC_PROJECT),
            ("PROJECT_SKU", SC_PROJECT_SKU),
            ("PROJECT_SKU_MODIFIER", SC_PROJECT_SKU_MODIFIER),
            ("CDP", SC_CDP),
        ] {
            assert_eq!(key(n), Some(c), "NVGMC_SC_{n}");
        }
        for (n, c) in [
            ("BRANDING_IS_QUADRO_GENERIC", BRANDING_IS_QUADRO_GENERIC),
            ("BRANDING_IS_QUADRO_AD", BRANDING_IS_QUADRO_AD),
            ("BRANDING_IS_NVIDIA_NVS", BRANDING_IS_NVIDIA_NVS),
            ("BRANDING_IS_VGX", BRANDING_IS_VGX),
            ("BRANDING_IS_TESLA", BRANDING_IS_TESLA),
            ("BRANDING_IS_TITAN", BRANDING_IS_TITAN),
            ("BRANDING_IS_MOBILE", BRANDING_IS_MOBILE),
            ("BRANDING_IS_GEFORCE_SMB", BRANDING_IS_GEFORCE_SMB),
            ("BRANDING_IS_CMP_SKU", BRANDING_IS_CMP_SKU),
            ("MISC_FEATURES_IS_MIG_SUPPORTED", MISC_IS_MIG_SUPPORTED),
            ("MISC_FEATURES_IS_SELF_HOSTED", MISC_IS_SELF_HOSTED),
            ("MISC_FEATURES_IS_ATS_SUPPORTED", MISC_IS_ATS_SUPPORTED),
            ("MISC_FEATURES_IS_GPU_UEFI", MISC_IS_GPU_UEFI),
            ("MISC_FEATURES_IS_EFI_INIT", MISC_IS_EFI_INIT),
            (
                "MISC_FEATURES_IS_BUS_RESET_REQUIRED",
                MISC_IS_BUS_RESET_REQUIRED,
            ),
            (
                "MISC_FEATURES_IS_PAGE_RETIREMENT_SUPPORTED",
                MISC_IS_PAGE_RETIREMENT_SUPPORTED,
            ),
            (
                "MISC_FEATURES_IS_SPLIT_VAS_BETWEEN_SERVER_CLIENT_RM",
                MISC_IS_SPLIT_VAS_BETWEEN_SERVER_CLIENT_RM,
            ),
            (
                "MISC_FEATURES_IS_CL_ROOTPORT_NEEDS_NOSNOOP_WAR",
                MISC_IS_CL_ROOTPORT_NEEDS_NOSNOOP_WAR,
            ),
            (
                "MISC_FEATURES_IS_POISON_FUSE_ENABLED",
                MISC_IS_POISON_FUSE_ENABLED,
            ),
            (
                "MISC_FEATURES_IS_SYS_L2_CACHE_COHERENT",
                MISC_IS_SYS_L2_CACHE_COHERENT,
            ),
            (
                "POWER_FEATURES_IS_GC6_RTD3_ALLOWED",
                POWER_IS_GC6_RTD3_ALLOWED,
            ),
            (
                "POWER_FEATURES_IS_GC8_RTD3_ALLOWED",
                POWER_IS_GC8_RTD3_ALLOWED,
            ),
            (
                "POWER_FEATURES_IS_GCOFF_RTD3_ALLOWED",
                POWER_IS_GCOFF_RTD3_ALLOWED,
            ),
            (
                "POWER_FEATURES_IS_GCOFF_LEGACY_ALLOWED",
                POWER_IS_GCOFF_LEGACY_ALLOWED,
            ),
            (
                "FB_REGION_FLAGS_IS_COMPRESSION_SUPPORTED",
                FB_REGION_IS_COMPRESSION_SUPPORTED,
            ),
            (
                "FB_REGION_FLAGS_IS_ISO_SUPPORTED",
                FB_REGION_IS_ISO_SUPPORTED,
            ),
            ("FB_REGION_FLAGS_IS_PROTECTED", FB_REGION_IS_PROTECTED),
        ] {
            assert_eq!(bit(n), Some((c, c)), "NVGMC_SC_{n}");
        }
    }

    #[test]
    fn field_list_matches_the_oracle_dump() {
        let total: usize = v::STATIC_FIELDS.iter().map(|f| f.1).sum();
        assert_eq!(flatten(&StaticConfig::new()).len(), total);
    }

    #[test]
    fn decoder_matches_nvidia() {
        for (n, c) in v::STATIC.iter().enumerate() {
            let (st, s) = decode(c.kv);
            assert_eq!(st, c.status, "stream {n}: status");
            let got: Vec<(u16, u64)> = flatten(&s)
                .into_iter()
                .enumerate()
                .filter(|&(_, x)| x != 0)
                .map(|(i, x)| (i as u16, x))
                .collect();
            assert_eq!(got.as_slice(), c.fields, "stream {n}: fields");
        }
    }

    #[test]
    fn decoding_again_clears_what_the_last_response_set() {
        let mut s = StaticConfig::new();
        let kv = words_to_bytes(v::STATIC[0].kv);
        decode_static_info(&kv, v::STATIC[0].kv.len() as u32, &mut s);
        s.vmmu_segment_size = 7;
        assert_eq!(decode_static_info(&[], 0, &mut s), NV_OK);
        let mut want = StaticConfig::new();
        want.vmmu_segment_size = 7;
        want.vgx_version = s.vgx_version;
        assert_eq!(s, want);
    }

    #[test]
    fn engine_map_matches_nvidia() {
        let mut got = Vec::new();
        for t in 0..0x20 {
            for i in 0..64 {
                if let Some(rm) = rm_engine_type(t, i) {
                    got.push((t, i, rm));
                }
            }
        }
        assert_eq!(got.as_slice(), v::GMC_ENGINE_TO_RM);
        // NVGMC_ENGINE_ID_NUM keeps 16 bits of the type.
        assert_eq!(rm_engine_type(0x1_0001, 0), Some(1));
    }

    /// The 620 decode feeds the kernel the same `StaticInfo` the 580 path reads out of GspStaticConfigInfo bytes.
    #[test]
    fn kernel_info_matches_the_580_parse() {
        use crate::gpu::ga10x_gsp::{parse_static_info, static_info as o};
        let (st, s) = decode(v::STATIC[0].kv);
        assert_eq!(st, NV_OK);
        let mut b = std::vec![0u8; o::BYTES];
        let put = |b: &mut [u8], at: usize, x: &[u8]| b[at..at + x.len()].copy_from_slice(x);
        put(&mut b, o::GID + 8, &16u32.to_le_bytes());
        put(&mut b, o::GID + 12, &s.gid[..16]);
        put(&mut b, o::FB_REGIONS, &s.num_fb_regions.to_le_bytes());
        for (i, r) in s.fb_region.iter().enumerate() {
            let e = o::FB_REGIONS + 8 + i * o::FB_REGION_BYTES;
            put(&mut b, e, &r.base.to_le_bytes());
            put(&mut b, e + 8, &r.limit.to_le_bytes());
            put(&mut b, e + 16, &r.reserved.to_le_bytes());
            b[e + 0x1e] = r.flag(FB_REGION_IS_PROTECTED).into();
        }
        for (k, c) in s.engine_caps.iter().enumerate() {
            put(&mut b, o::ENGINE_CAPS + 4 * k, &c.to_le_bytes());
        }
        put(&mut b, o::FB_LENGTH, &s.fb_length.to_le_bytes());
        put(&mut b, o::BAR1_PDE, &s.bar1_pde_base.to_le_bytes());
        put(&mut b, o::BAR2_PDE, &s.bar2_pde_base.to_le_bytes());
        b[o::SPLIT_VAS] = s.misc(MISC_IS_SPLIT_VAS_BETWEEN_SERVER_CLIENT_RM).into();
        put(&mut b, o::INTERNAL_CLIENT, &s.internal_client.to_le_bytes());
        put(&mut b, o::INTERNAL_DEVICE, &s.internal_device.to_le_bytes());
        put(
            &mut b,
            o::INTERNAL_SUBDEVICE,
            &s.internal_subdevice.to_le_bytes(),
        );
        let k = s.kernel_info().unwrap();
        assert_eq!(k, parse_static_info(&b).unwrap());
        assert!(k.uuid.is_some() && k.split_vas && k.heap_limit > k.heap_base);
        // No usable region: the same refusal as the 580 path.
        let (_, empty) = decode(&[]);
        assert!(empty.kernel_info().is_err());
    }
}

mod from_580 {
    extern crate std;
    use super::super::*;
    use crate::gpu::ga10x_gsp as fw;
    use crate::gpu::nvkv;
    use std::format;
    use std::vec;
    use std::vec::Vec;

    fn laptop_580() -> fw::SystemInfo {
        fw::SystemInfo {
            bar0: 0xa000_0000,
            bar1: 0x40_0000_0000,
            bar3: 0x41_0000_0000,
            io: 0x5000,
            bdf: 0x0100,
            max_user_va: 0x7fff_ffff_f000,
            pci_config_mirror_base: 0x88000,
            pci_config_mirror_size: 0x1000,
            vendor: 0x10de,
            device: 0x28a0,
            subsystem_vendor: 0x1028,
            subsystem_device: 0x0b2a,
            revision: 0xa1,
            behind_bridge: true,
            flr_supported: true,
            bar0_64b: true,
            is_passthru: false,
            link_cap: 0x0047_ac44,
            host_page_size: 4096,
        }
    }

    /// What `nv_rs_ga10x_fill_acpi_sysinfo` writes on an Optimus laptop.
    fn with_acpi(b: &mut [u8]) {
        use acpi_580 as a;
        let w32 = |b: &mut [u8], at: usize, x: u32| b[at..at + 4].copy_from_slice(&x.to_le_bytes());
        b[a::VALID] = 1;
        w32(b, a::DOD_STATUS, 0);
        w32(b, a::DOD_LEN, 12);
        for (i, id) in [0x8001_0100u32, 0x8001_0400, 0x8001_0110]
            .iter()
            .enumerate()
        {
            w32(b, a::DOD_IDS + 4 * i, *id);
        }
        w32(b, a::JT_STATUS, 0);
        w32(b, a::JT_CAPS, 0x2000_1a1f);
        b[a::JT_REV_ID..a::JT_REV_ID + 2].copy_from_slice(&0x200u16.to_le_bytes());
        w32(b, a::CAPS_STATUS, 0);
        w32(b, a::OPTIMUS_CAPS, 0x1f001);
        b[a::IS_PRIMARY] = 0;
    }

    #[test]
    fn acpi_offsets_are_the_ones_the_c_shim_writes() {
        use acpi_580 as a;
        let c = include_str!("../../../../kernel-open/nvidia/ga10x_adapter.c");
        for want in [
            format!("sysinfo[{:#05x}] = primary;", a::IS_PRIMARY),
            format!("sysinfo[{:#05x}] = 1u;", a::VALID),
            format!("memcpy(sysinfo + {:#05x}, &dod_status,", a::DOD_STATUS),
            format!("memcpy(sysinfo + {:#05x}, &dod_len,", a::DOD_LEN),
            format!("memcpy(sysinfo + {:#05x} + i * 4, &id,", a::DOD_IDS),
            format!("memcpy(sysinfo + {:#05x}, &jt_status,", a::JT_STATUS),
            format!("memcpy(sysinfo + {:#05x}, &jt_caps,", a::JT_CAPS),
            format!("memcpy(sysinfo + {:#05x}, &rev,", a::JT_REV_ID),
            format!("sysinfo[{:#05x}] = 0;", a::JT_SBIOS_CAPS),
            format!("memcpy(sysinfo + {:#05x}, &opt_status,", a::CAPS_STATUS),
            format!("memcpy(sysinfo + {:#05x}, &opt_caps,", a::OPTIMUS_CAPS),
        ] {
            assert!(c.contains(&want), "ga10x_adapter.c no longer has `{want}`");
        }
        assert!(c.contains(&format!("len < {:#x}u", fw::SYSTEM_INFO_BYTES)));
    }

    #[test]
    fn laptop_inputs_map_and_encode() {
        let s = laptop_580();
        let mut b = vec![0u8; fw::SYSTEM_INFO_BYTES];
        fw::write_system_info(&mut b, &s).unwrap();
        with_acpi(&mut b);
        let mut reg = vec![0u8; 256];
        let n = fw::write_registry(&mut reg).unwrap();
        // stock's MUX rows for these IDs on a node with no matching child (NV_ERR_GENERIC), and the chipset
        // search's result for the laptop (chipset_ids_vectors.rs, "laptop")
        let n_mux = crate::gpu::chipset_ids::write_mux_580(&mut b, |_, _, _| 0xffff).unwrap();
        assert_eq!(n_mux, 3);
        let cl = crate::gpu::chipset_ids::ChipsetIds {
            fhb: BusInfo {
                device_id: 0x4637,
                vendor_id: 0x8086,
                subdevice_id: 0x8bc2,
                subvendor_id: 0x103c,
                revision_id: 2,
            },
            chipset_id: BusInfo {
                device_id: 0x4637,
                vendor_id: 0x8086,
                subdevice_id: 0x8bc2,
                subvendor_id: 0x103c,
                revision_id: 0,
            },
            ..crate::gpu::chipset_ids::ChipsetIds::zeroed()
        };
        let mut dod = [0u32; acpi_580::DOD_MAX];
        let mut mux = [MuxRow::default(); crate::gpu::chipset_ids::MUX_MAX];
        let si = system_info_from_580(&s, &b, &cl, &mut dod, &mut mux, &reg[..n]);

        assert_eq!(si.pci_device_id, 0x28a0_10de);
        assert_eq!(si.pci_sub_device_id, 0x0b2a_1028);
        assert_eq!(si.pci_revision_id, 0xa1);
        assert_eq!(si.gpu_phys_addr, [s.bar0, s.bar1, s.bar3, s.io]);
        assert_eq!(si.nv_domain_bus_device_func, s.bdf);
        assert_eq!(si.oor_arch, 0);
        let bif = si.bif.unwrap();
        assert_eq!(
            (bif.pci_config_mirror_base, bif.pci_config_mirror_size),
            (0x88000, 0x1000)
        );
        assert!(bif.flr_supported && bif.bar0_64b_supported && bif.link_cap == s.link_cap);
        let core = si.core_logic.unwrap();
        assert_eq!(core.pdb_properties, 1);
        assert_eq!(
            (core.chipset_id, core.fhb, core.chipset),
            (0, cl.fhb, cl.chipset_id)
        );
        let acpi = si.acpi.unwrap();
        assert_eq!(acpi.dod_ids, &[0x8001_0100, 0x8001_0400, 0x8001_0110]);
        assert_eq!(
            (acpi.jt_caps, acpi.jt_rev_id, acpi.optimus_caps),
            (0x2000_1a1f, 0x200, 0x1f001)
        );
        assert_eq!(acpi.mux.len(), 3);
        assert_eq!(
            (acpi.mux[1].mode, acpi.mux[1].part, acpi.mux[1].state),
            (
                MuxElement {
                    acpi_id: 0x8001_0400,
                    mode: 0,
                    status: 0xffff
                },
                MuxElement {
                    acpi_id: 0x8001_0400,
                    mode: 0,
                    status: 0x56
                },
                MuxElement {
                    acpi_id: 0x8001_0400,
                    mode: 0,
                    status: 0xffff
                },
            )
        );
        assert!(si.pcie.gpu_behind_bridge && !si.platform.is_primary && !si.platform.is_passthru);

        // It encodes, and the stream ends with the three registry DWORDs.
        let mut out = vec![0u8; SYSTEM_INFO_KEY_LIMIT as usize * 8];
        let (st, count) = encode_system_info(&si, &mut out, SYSTEM_INFO_KEY_LIMIT);
        assert_eq!(st, NV_OK);
        let mut keys: Vec<(u64, u64)> = Vec::new();
        nvkv::decode(&out, count, |_, key, v| {
            keys.push((key, v.get(0).unwrap_or(0)));
            true
        })
        .unwrap();
        let regs: Vec<u64> = keys
            .iter()
            .filter(|k| k.0 == SI_REGKEY_VALUE_U32)
            .map(|k| k.1)
            .collect();
        assert_eq!(regs, [1, 1, 1]);
        assert!(keys.contains(&(SI_PCI_DEVICE_ID, 0x28a0_10de)));
        assert!(keys.contains(&(SI_NV_DOMAIN_BUS_DEVICE_FUNC, 0x0100)));
        assert!(keys.contains(&(SI_ACPI_DOD_ACPI_IDS, 0x8001_0100)));
        assert!(keys.contains(&(SI_FHB_BUSINFO, 0x103c_8bc2_8086_4637)));
        assert!(keys.contains(&(SI_FHB_BUSINFO_REVISION_ID, 2)));
        assert!(keys.contains(&(SI_ACPI_MUX_TABLE_LEN, 3)));
        assert!(keys.contains(&(SI_ACPI_MUX_PART_ACPI_ID, 0x8001_0110)));
    }

    #[test]
    fn no_acpi_handle_sends_no_acpi_keys() {
        let s = laptop_580();
        let mut b = vec![0u8; fw::SYSTEM_INFO_BYTES];
        fw::write_system_info(&mut b, &s).unwrap();
        b[acpi_580::IS_PRIMARY] = 1;
        let mut dod = [7u32; acpi_580::DOD_MAX];
        let mut mux = [MuxRow {
            mode: MuxElement {
                acpi_id: 7,
                mode: 7,
                status: 7,
            },
            ..MuxRow::default()
        }; crate::gpu::chipset_ids::MUX_MAX];
        let cl = crate::gpu::chipset_ids::ChipsetIds::zeroed();
        let si = system_info_from_580(&s, &b, &cl, &mut dod, &mut mux, &[]);
        assert!(si.acpi.is_none() && si.platform.is_primary);
        assert_eq!(dod, [0; acpi_580::DOD_MAX]);
        assert_eq!(mux, [MuxRow::default(); crate::gpu::chipset_ids::MUX_MAX]);
    }
}
