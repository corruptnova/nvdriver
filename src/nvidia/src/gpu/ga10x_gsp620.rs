//! GA10x/AD10x GSP-RM 620.73.04 boot ABI: the parts that need no hardware.
//!
//! The 580.178.04 path (`ga10x_gsp`) stays the default. This module holds what changed for GSP-RM 620.73.04
//! (reports/r620-gsp-ada/PLAN.md, M1), each derived from NVIDIA's open-gpu-kernel-modules at tag 620.73.04:
//!
//! - the message queue shared memory: command queue 256 KiB, status queue 512 KiB (`_getMsgQueueParams`,
//!   `message_queue_cpu.c`), page table first;
//! - msgq v2 (`src/libraries/msgq/msgq.c`): a 32-byte `msgqTxHeader` with no pointers in shared memory; the
//!   read and write pointers are free-running `u32` counters in the `NV_PGSP_QUEUE_*` / `NV_PGSP_MSGQ_*`
//!   registers (`gpuGetGspMsgQueueRegisters_TU102`), so every pointer difference wraps;
//! - the queue element: an MCTP transport header and an NVDM header instead of the 580 checksum / sequence
//!   header (`GspMsgQueueSendCommand`, `GspMsgQueueReceiveStatus`);
//! - `GSP_ARGUMENTS_CACHED` with its magic, size, flags, the `MESSAGE_QUEUE_INIT_ARGUMENTS` element geometry and
//!   `bindataArgs`, the radix3 of `ucodes_<family>.bin` (`kgspPopulateGspRmInitArgs_IMPL`);
//! - the firmware heap size (`_kgspCalculateFwHeapSize` with the AD10x HAL values of `g_kernel_gsp_nvoc`);
//! - `GspFwWprMetaV1.pagingConfig` in the bytes 580 left as padding.
//!
//! Layouts and constants are checked against `ga10x_gsp620_vectors.rs`, which `tools/oracle_ga10x_gsp620.py`
//! prints by compiling NVIDIA's 620.73.04 headers.

use crate::gpu::ga10x_gsp::{
    align_up, rd16, rd32, span, span_mut, wr16, wr32, wr64, zero, Error, Result, GSP_PAGE,
};
use crate::gpu::gsp_boot::GspFwWprMeta;

// ---- registers (dev_gsp.h; AD10x uses gpuGetGspMsgQueueRegisters_TU102, queue index 0) ----

/// `NV_PGSP_QUEUE_HEAD(0)`: the command queue's write pointer, written by the CPU.
pub const REG_CMDQ_HEAD: u32 = 0x0011_0c00;
/// `NV_PGSP_QUEUE_TAIL(0)`: the command queue's read pointer, written by GSP-RM.
pub const REG_CMDQ_TAIL: u32 = 0x0011_0c04;
/// `NV_PGSP_MSGQ_HEAD(0)`: the status queue's write pointer, written by GSP-RM.
pub const REG_STATQ_HEAD: u32 = 0x0011_0c80;
/// `NV_PGSP_MSGQ_TAIL(0)`: the status queue's read pointer, written by the CPU.
pub const REG_STATQ_TAIL: u32 = 0x0011_0c84;

// ---- queue geometry (_getMsgQueueParams on silicon, no Confidential Computing) ----

pub const CMDQ_BYTES: u64 = 0x4_0000;
pub const STATQ_BYTES: u64 = 0x8_0000;
/// `queueElementSizeMin` = `RM_PAGE_SIZE`: the msgq entry size.
pub const ELEMENT_SIZE_MIN: u32 = 0x1000;
/// `queueElementSizeMax` = 16 pages: the largest record, header included.
pub const ELEMENT_SIZE_MAX: u32 = 0x1_0000;
/// `queueHeaderAlign` (log2).
pub const QUEUE_HEADER_ALIGN: u32 = 4;
/// `queueElementAlign` = `RM_PAGE_SHIFT` (log2).
pub const QUEUE_ELEMENT_ALIGN: u32 = 12;
/// `GSP_MSG_QUEUE_ELEMENT_SIZE_NO_ENCRYPTION`: the header before the RPC payload.
pub const ELEMENT_HDR_BYTES: u32 = 24;

/// The shared memory of the RM queues: the page table (one PTE per 4 KiB page of the whole buffer), then the
/// command queue, then the status queue, each page aligned.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct QueueLayout {
    /// `pageTableEntryCount`: pages of both queues plus the pages of the page table itself.
    pub pte_count: u32,
    /// `pageTableSize`: the PTE array rounded up to a page. Also `cmdQueueOffset`.
    pub page_table_bytes: u64,
    pub cmdq_bytes: u64,
    pub statq_bytes: u64,
}

impl QueueLayout {
    /// The silicon default: 256 KiB command queue, 512 KiB status queue.
    pub const fn silicon() -> Self {
        // Both sizes are page multiples, so this cannot fail.
        match Self::new(CMDQ_BYTES, STATQ_BYTES) {
            Ok(l) => l,
            Err(_) => unreachable!(),
        }
    }

    pub const fn new(cmdq_bytes: u64, statq_bytes: u64) -> Result<Self> {
        if cmdq_bytes == 0
            || statq_bytes == 0
            || !cmdq_bytes.is_multiple_of(GSP_PAGE)
            || !statq_bytes.is_multiple_of(GSP_PAGE)
            || cmdq_bytes > u32::MAX as u64
            || statq_bytes > u32::MAX as u64
        {
            return Err(Error::BadLayout);
        }
        let queue_pages = (cmdq_bytes + statq_bytes) / GSP_PAGE;
        let pte_count = queue_pages + (queue_pages * 8).div_ceil(GSP_PAGE);
        if pte_count > u32::MAX as u64 {
            return Err(Error::BadLayout);
        }
        Ok(Self {
            pte_count: pte_count as u32,
            page_table_bytes: align_up(pte_count * 8, GSP_PAGE),
            cmdq_bytes,
            statq_bytes,
        })
    }

    pub const fn cmdq_offset(&self) -> u64 {
        self.page_table_bytes
    }

    pub const fn statq_offset(&self) -> u64 {
        self.page_table_bytes + self.cmdq_bytes
    }

    pub const fn total_bytes(&self) -> u64 {
        self.page_table_bytes + self.cmdq_bytes + self.statq_bytes
    }

    /// Fills the page table of a physically contiguous shared buffer at `dma`: entry `i` is the address of page
    /// `i` (`memdescGetPhysAddrs` with an `RM_PAGE_SIZE` stride over `pageTableEntryCount` pages).
    pub fn write_page_table(&self, shm: &mut [u8], dma: u64) -> Result<()> {
        for i in 0..u64::from(self.pte_count) {
            let pa = dma.checked_add(i * GSP_PAGE).ok_or(Error::BadLayout)?;
            wr64(shm, (i * 8) as usize, pa)?;
        }
        Ok(())
    }
}

// ---- msgq v2 (msgq_priv.h, msgq.c) ----

pub const MSGQ_VERSION_MAJOR: u16 = 2;
pub const MSGQ_VERSION_MINOR: u16 = 0;
pub const MSGQ_TX_HEADER_BYTES: u32 = 32;
pub const MSGQ_MSG_SIZE_MIN: u32 = 16;
pub const MSGQ_META_MIN_ALIGN: u32 = 3;
pub const MSGQ_META_MAX_ALIGN: u32 = 12;

/// The fields of a `msgqTxHeader` (`versionMajor`, `versionMinor`, `size`, `msgSize`, `msgCount`, `entryOff`,
/// then 12 reserved bytes).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct MsgqTxHeader {
    pub version_major: u16,
    pub version_minor: u16,
    pub size: u32,
    pub msg_size: u32,
    pub msg_count: u32,
    pub entry_off: u32,
}

impl MsgqTxHeader {
    /// `msgqTxCreate`'s checks and header for a queue of `size` bytes with `msg_size`-byte entries. `None` where
    /// it returns -1.
    pub const fn create(
        size: u32,
        msg_size: u32,
        hdr_align: u32,
        entry_align: u32,
    ) -> Option<Self> {
        if msg_size < MSGQ_MSG_SIZE_MIN || msg_size > size {
            return None;
        }
        if hdr_align < MSGQ_META_MIN_ALIGN || hdr_align > MSGQ_META_MAX_ALIGN {
            return None;
        }
        if entry_align < MSGQ_META_MIN_ALIGN || entry_align > MSGQ_META_MAX_ALIGN {
            return None;
        }
        let entry_off = align_up(MSGQ_TX_HEADER_BYTES as u64, 1u64 << entry_align) as u32;
        // `size < entryOff + msgSize` in NvU32: both are at most 4 GiB minus a page here, so no wrap.
        if (size as u64) < entry_off as u64 + msg_size as u64 {
            return None;
        }
        Some(Self {
            version_major: MSGQ_VERSION_MAJOR,
            version_minor: MSGQ_VERSION_MINOR,
            size,
            msg_size,
            msg_count: (size - entry_off) / msg_size,
            entry_off,
        })
    }

    /// The command queue header the CPU writes: `msgqTxCreate(cmdq, commandQueueSize, queueElementSizeMin,
    /// queueHeaderAlign, queueElementAlign)`.
    pub const fn command_queue(layout: &QueueLayout) -> Option<Self> {
        Self::create(
            layout.cmdq_bytes as u32,
            ELEMENT_SIZE_MIN,
            QUEUE_HEADER_ALIGN,
            QUEUE_ELEMENT_ALIGN,
        )
    }

    /// Writes the whole 32-byte header (reserved bytes zero) at the start of `q`.
    pub fn write(&self, q: &mut [u8]) -> Result<()> {
        zero(span_mut(q, 0, MSGQ_TX_HEADER_BYTES as usize)?);
        wr16(q, 0, self.version_major)?;
        wr16(q, 2, self.version_minor)?;
        wr32(q, 4, self.size)?;
        wr32(q, 8, self.msg_size)?;
        wr32(q, 12, self.msg_count)?;
        wr32(q, 16, self.entry_off)
    }

    pub fn read(q: &[u8]) -> Result<Self> {
        Ok(Self {
            version_major: rd16(q, 0)?,
            version_minor: rd16(q, 2)?,
            size: rd32(q, 4)?,
            msg_size: rd32(q, 8)?,
            msg_count: rd32(q, 12)?,
            entry_off: rd32(q, 16)?,
        })
    }

    /// Byte offset in the queue of entry `slot`.
    pub const fn entry(&self, slot: u32) -> u64 {
        self.entry_off as u64 + slot as u64 * self.msg_size as u64
    }
}

/// Why `msgqRxLink` refused the other side's header; the value is its return code.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(i32)]
pub enum RxLinkError {
    MsgSizeTooSmall = -2,
    MsgSizeTooLarge = -3,
    EntryOffTooLarge = -6,
    SizeMismatch = -7,
    MsgSizeMismatch = -8,
    VersionMismatch = -9,
    MsgCountMismatch = -10,
    EntryOffTooSmall = -12,
}

/// `msgqRxLink`: validates the header GSP-RM wrote at the start of the status queue, in its order of checks.
/// (`-1`, `-4`, `-5` and `-11` are about the CPU's own state and do not apply to a header.)
pub fn rx_link(
    their: &MsgqTxHeader,
    size: u32,
    msg_size: u32,
) -> core::result::Result<(), RxLinkError> {
    if msg_size < MSGQ_MSG_SIZE_MIN {
        return Err(RxLinkError::MsgSizeTooSmall);
    }
    if msg_size > size {
        return Err(RxLinkError::MsgSizeTooLarge);
    }
    if their.entry_off < MSGQ_TX_HEADER_BYTES {
        return Err(RxLinkError::EntryOffTooSmall);
    }
    if their.entry_off > size - msg_size {
        return Err(RxLinkError::EntryOffTooLarge);
    }
    if their.size != size {
        return Err(RxLinkError::SizeMismatch);
    }
    if their.msg_size != msg_size {
        return Err(RxLinkError::MsgSizeMismatch);
    }
    if their.version_major != MSGQ_VERSION_MAJOR {
        return Err(RxLinkError::VersionMismatch);
    }
    if their.msg_count != (size - their.entry_off) / msg_size {
        return Err(RxLinkError::MsgCountMismatch);
    }
    Ok(())
}

/// The CPU's transmit side of the command queue (`msgqMetadata.tx*`). `read_tail` reads `REG_CMDQ_TAIL`; it is
/// called only where `msgqTxGetFreeSpace` reads the register.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TxRing {
    pub msg_count: u32,
    pub write_ptr: u32,
    pub read_ptr: u32,
    pub free: u32,
}

impl TxRing {
    /// The state after `msgqTxCreate`; the caller then writes 0 to `REG_CMDQ_HEAD`.
    pub const fn new(msg_count: u32) -> Self {
        Self {
            msg_count,
            write_ptr: 0,
            read_ptr: 0,
            free: msg_count,
        }
    }

    /// `msgqTxGetFreeSpace` with the register value `tail`.
    pub fn update_free(&mut self, tail: u32) -> u32 {
        let mut new_read = tail;
        if self.write_ptr.wrapping_sub(new_read) > self.msg_count {
            new_read =
                if new_read == 0 && self.write_ptr.wrapping_sub(self.read_ptr) == self.msg_count {
                    self.write_ptr
                } else {
                    self.read_ptr
                };
        }
        self.read_ptr = new_read;
        self.free = self
            .msg_count
            .wrapping_sub(self.write_ptr.wrapping_sub(self.read_ptr));
        self.free
    }

    /// `msgqTxGetWriteBuffer(n)`: the slot of the `n`-th entry after the write pointer, or `None` while the queue
    /// has no room for it.
    pub fn write_slot(&mut self, n: u32, read_tail: impl FnOnce() -> u32) -> Option<u32> {
        if self.msg_count == 0 || (n >= self.free && n >= self.update_free(read_tail())) {
            return None;
        }
        Some(self.write_ptr.wrapping_add(n) % self.msg_count)
    }

    /// `msgqTxSubmitBuffers(n)`: returns the value to write to `REG_CMDQ_HEAD` after a store fence.
    pub fn submit(&mut self, n: u32, read_tail: impl FnOnce() -> u32) -> Option<u32> {
        if n > self.free && n > self.update_free(read_tail()) {
            return None;
        }
        self.write_ptr = self.write_ptr.wrapping_add(n);
        self.free = self.free.wrapping_sub(n);
        Some(self.write_ptr)
    }
}

/// The CPU's receive side of the status queue (`msgqMetadata.rx*`). `read_head` reads `REG_STATQ_HEAD`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct RxRing {
    pub msg_count: u32,
    pub write_ptr: u32,
    pub read_ptr: u32,
    pub avail: u32,
}

impl RxRing {
    /// The state after `msgqRxLink`; the caller then writes 0 to `REG_STATQ_TAIL`.
    pub const fn new(msg_count: u32) -> Self {
        Self {
            msg_count,
            write_ptr: 0,
            read_ptr: 0,
            avail: 0,
        }
    }

    /// `msgqRxGetReadAvailable` with the register value `head`.
    pub fn update_avail(&mut self, head: u32) -> u32 {
        let mut new_write = head;
        if new_write.wrapping_sub(self.read_ptr) > self.msg_count {
            new_write =
                if new_write == 0 && self.write_ptr.wrapping_sub(self.read_ptr) == self.msg_count {
                    self.read_ptr
                } else {
                    self.write_ptr
                };
        }
        self.write_ptr = new_write;
        self.avail = self.write_ptr.wrapping_sub(self.read_ptr);
        self.avail
    }

    /// `msgqRxGetReadBuffer(n)`: the slot of the `n`-th unread entry, or `None` if GSP-RM has not written it.
    pub fn read_slot(&mut self, n: u32, read_head: impl FnOnce() -> u32) -> Option<u32> {
        if self.msg_count == 0 || (n >= self.avail && n >= self.update_avail(read_head())) {
            return None;
        }
        Some(self.read_ptr.wrapping_add(n) % self.msg_count)
    }

    /// `msgqRxMarkConsumed(n)`: returns the value to write to `REG_STATQ_TAIL` after a store fence.
    pub fn consume(&mut self, n: u32, read_head: impl FnOnce() -> u32) -> Option<u32> {
        if n > self.avail && n > self.update_avail(read_head()) {
            return None;
        }
        self.read_ptr = self.read_ptr.wrapping_add(n);
        self.avail = self.avail.wrapping_sub(n);
        Some(self.read_ptr)
    }
}

// ---- queue element (message_queue_priv.h, mctp_format.h, nvdm_format.h) ----

/// "MCTP": a record not read yet.
pub const MCTP_MAGIC: u32 = 0x4d43_5450;
/// "SEEN": written over `mctpMagic` in shared memory once the CPU has read the record.
pub const MCTP_MAGIC_SEEN: u32 = 0x5345_454e;
pub const NVDM_TYPE_RM_RPC: u8 = 0x25;
pub const NVDM_TYPE_GMCAPI: u8 = 0x26;
pub const MCTP_VENDOR_ID_NV: u32 = 0x10de;
const MCTP_MSG_TYPE_VENDOR_PCI: u32 = 0x7e;

/// `mctpCreateTransportHeader(som, eom, seid, deid, seq)`: version 1 in bits 3:0.
pub const fn mctp_transport_header(som: bool, eom: bool, seid: u8, deid: u8, seq: u8) -> u32 {
    0x1 | (deid as u32) << 8
        | (seid as u32) << 16
        | ((seq as u32) & 0x3) << 28
        | (eom as u32) << 30
        | (som as u32) << 31
}

/// `mctpCreateNvdmHeader(nvdmType)`: PCI vendor-defined message, vendor 0x10de, NVDM type in bits 31:24.
pub const fn mctp_nvdm_header(nvdm_type: u8) -> u32 {
    MCTP_MSG_TYPE_VENDOR_PCI | MCTP_VENDOR_ID_NV << 8 | (nvdm_type as u32) << 24
}

/// `gspMsgQueueBytesToElements`.
pub const fn bytes_to_elements(bytes: u32) -> u32 {
    bytes.div_ceil(ELEMENT_SIZE_MIN)
}

pub const MAX_PAYLOAD: usize = (ELEMENT_SIZE_MAX - ELEMENT_HDR_BYTES) as usize;

/// `GspMsgQueueSendCommand` without encryption: writes the element header before the `payload_len` bytes the
/// caller has already placed at `out[ELEMENT_HDR_BYTES..]` and returns how many queue entries the record spans.
/// Entry `i` of the record is `out[i * ELEMENT_SIZE_MIN..][..ELEMENT_SIZE_MIN]`.
pub fn frame_element(out: &mut [u8], nvdm_type: u8, payload_len: usize) -> Result<u32> {
    if payload_len > MAX_PAYLOAD {
        return Err(Error::BadLayout); // NV_ERR_INVALID_PARAM_STRUCT
    }
    let mctp_payload = ELEMENT_HDR_BYTES + payload_len as u32;
    let elements = bytes_to_elements(mctp_payload);
    span(out, 0, (elements * ELEMENT_SIZE_MIN) as usize)?;
    wr32(out, 0, MCTP_MAGIC)?;
    wr32(out, 4, mctp_payload)?;
    wr32(out, 8, mctp_transport_header(true, true, 0, 0, 0))?;
    wr32(out, 12, mctp_nvdm_header(nvdm_type))?;
    wr32(out, 16, payload_len as u32)?;
    wr32(out, 20, 0)?;
    Ok(elements)
}

/// The length check `GspMsgQueueReceiveStatus` makes on the first entry, before copying the rest: the number of
/// entries the record spans.
pub fn received_elements(first: &[u8]) -> Result<u32> {
    let size = rd32(first, 4)?;
    if !(ELEMENT_HDR_BYTES..=ELEMENT_SIZE_MAX).contains(&size) {
        return Err(Error::BadLayout); // NV_ERR_INVALID_PARAM_STRUCT; NVIDIA retries the read
    }
    Ok(bytes_to_elements(size))
}

/// A record read from the status queue.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Received {
    pub nvdm_type: u8,
    /// `mctpMagic` was "SEEN": a stale record. NVIDIA marks it consumed and retries (up to 16 times).
    pub stale: bool,
    /// Bytes after the 24-byte header (`mctpPayloadSize - queueElementHdrSize`).
    pub payload_len: u32,
    pub elements: u32,
}

/// `GspMsgQueueReceiveStatus`'s protocol checks on a whole record copied out of the queue, in its order: length,
/// MCTP version, vendor, magic. Afterwards the CPU writes `MCTP_MAGIC_SEEN` over the first entry's
/// `mctpMagic` in shared memory (unless the record was already stale).
pub fn parse_received(rec: &[u8]) -> Result<Received> {
    let elements = received_elements(rec)?;
    let size = rd32(rec, 4)?;
    let mctp = rd32(rec, 8)?;
    let nvdm = rd32(rec, 12)?;
    let magic = rd32(rec, 0)?;
    if mctp & 0xf != 1 || (nvdm >> 8) & 0xffff != MCTP_VENDOR_ID_NV {
        return Err(Error::Unsupported); // NV_ERR_INVALID_DATA
    }
    if magic != MCTP_MAGIC && magic != MCTP_MAGIC_SEEN {
        return Err(Error::BadMagic); // NV_ERR_INVALID_DATA
    }
    span(rec, 0, size as usize)?;
    Ok(Received {
        nvdm_type: (nvdm >> 24) as u8,
        stale: magic == MCTP_MAGIC_SEEN,
        payload_len: size - ELEMENT_HDR_BYTES,
        elements,
    })
}

// ---- GSP_ARGUMENTS_CACHED (gsp_init_args.h) ----

/// "GSP ": `GSP_ARGUMENTS_MAGIC_VALUE`.
pub const GSP_ARGS_MAGIC: u32 = 0x2050_5347;
pub const GSP_ARGS_BYTES: usize = 200;
pub const GSP_ARGS_FLAG_IN_PM_TRANSITION: u64 = 0x01;
pub const GSP_ARGS_FLAG_STACK_IN_DMEM: u64 = 0x02;
pub const MQ_INIT_FLAG_ENCRYPTION: u64 = 0x01;
/// `NV_REG_STR_RM_GSP_PAGING_CONFIG_RM_STACK` (bit 5).
pub const PAGING_CONFIG_RM_STACK: u16 = 1 << 5;

pub const OFF_MQ: usize = 16;
pub const OFF_SR: usize = 80;
pub const OFF_GPU_INSTANCE: usize = 100;
pub const OFF_PROFILER: usize = 104;
pub const OFF_SYSMEM_HEAP: usize = 120;
pub const OFF_STATE_MONITOR: usize = 136;
pub const OFF_BINDATA: usize = 152;

/// What a normal (not resume-from-suspend) boot puts in `GSP_ARGUMENTS_CACHED`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct GspArgs {
    /// `sharedMemPhysAddr`: the address of the queues' first page (page table entry 0).
    pub shared_mem: u64,
    pub gpu_instance: u32,
    /// `RmGspPagingConfig` (default 0). Its RM_STACK bit clears `STACK_IN_DMEM`.
    pub paging_config: u16,
    /// `bindataArgs`: the radix3 of `ucodes_<family>.bin` and its size in bytes; 0 if there is none.
    pub bindata_radix3: u64,
    pub bindata_size: u64,
    /// Optional buffers, 0 when not allocated (NVIDIA leaves them zero then).
    pub profiler: (u64, u64),
    pub state_monitor: (u64, u64),
}

/// `kgspPopulateGspRmInitArgs_IMPL(pGspInitArgs = NULL)` on a GPU with FB and no Confidential Computing, with the
/// default `RmGspStackPlacement`. `ctxswDumpArgs`, `sysmemHeapArgs` and `vbiosOverrideArgs` stay zero.
pub fn write_gsp_args(out: &mut [u8], layout: &QueueLayout, a: &GspArgs) -> Result<()> {
    zero(span_mut(out, 0, GSP_ARGS_BYTES)?);
    wr32(out, 0, GSP_ARGS_MAGIC)?;
    wr16(out, 4, GSP_ARGS_BYTES as u16)?;
    let flags = if a.paging_config & PAGING_CONFIG_RM_STACK == 0 {
        GSP_ARGS_FLAG_STACK_IN_DMEM
    } else {
        0
    };
    wr64(out, 8, flags)?;
    wr64(out, OFF_MQ, 0)?; // flags: no encryption
    wr64(out, OFF_MQ + 8, a.shared_mem)?;
    wr64(out, OFF_MQ + 16, layout.cmdq_offset())?;
    wr64(out, OFF_MQ + 24, layout.statq_offset())?;
    wr32(out, OFF_MQ + 32, ELEMENT_HDR_BYTES)?;
    wr32(out, OFF_MQ + 36, ELEMENT_SIZE_MIN)?;
    wr32(out, OFF_MQ + 40, ELEMENT_SIZE_MAX)?;
    wr32(out, OFF_MQ + 44, QUEUE_HEADER_ALIGN)?;
    wr32(out, OFF_MQ + 48, QUEUE_ELEMENT_ALIGN)?;
    wr32(out, OFF_MQ + 52, layout.pte_count)?;
    // srInitArguments (OFF_SR): oldLevel = 0, flags = 0, already zero.
    wr32(out, OFF_GPU_INSTANCE, a.gpu_instance)?;
    wr64(out, OFF_PROFILER, a.profiler.0)?;
    wr64(out, OFF_PROFILER + 8, a.profiler.1)?;
    wr64(out, OFF_SYSMEM_HEAP, 0)?;
    wr64(out, OFF_STATE_MONITOR, a.state_monitor.0)?;
    wr64(out, OFF_STATE_MONITOR + 8, a.state_monitor.1)?;
    wr64(out, OFF_BINDATA, a.bindata_radix3)?;
    wr64(out, OFF_BINDATA + 8, a.bindata_size)
}

// ---- firmware heap (gsp_fw_heap.h, kernel_gsp.c _kgspCalculateFwHeapSize, AD10x HAL values) ----

/// `kgspGetFwHeapParamOsCarveoutSize_4b5307` on bare metal (GA102+).
pub const HEAP_OS_CARVEOUT: u64 = 7 << 20;
/// `fwHeapParamBaseSize` for TU10x/GA10x/AD10x.
pub const HEAP_BASE_SIZE: u64 = 8 << 20;
pub const HEAP_SIZE_PER_GB: u64 = 96 << 10;
pub const HEAP_CLIENT_ALLOC: u64 = (48 << 10) * 2048;
/// `fwHeapParamUcodeReclaim` for GA102+.
pub const HEAP_UCODE_RECLAIM: u64 = 55 << 20;
/// `kgspGetLibos3BaremetalMinWprHeapSizeMB_cb6d22`.
pub const HEAP_MIN_MB: u64 = 37;
/// `GSP_FW_HEAP_SIZE_OVERRIDE_LIBOS3_BAREMETAL_MAX_MB` (`kgspGetMaxWprHeapSizeMB_b2b553`).
pub const HEAP_MAX_MB: u64 = 265;

/// `kgspGetFwHeapSize` with no registry override and the scrubber supported (GA10x/AD10x), for `usable_fb`
/// bytes of FB.
pub const fn fw_heap_size(usable_fb: u64) -> u64 {
    let gb = usable_fb.div_ceil(1 << 30);
    let heap = HEAP_OS_CARVEOUT
        + HEAP_BASE_SIZE
        + align_up(HEAP_SIZE_PER_GB * gb, 1 << 20)
        + align_up(HEAP_CLIENT_ALLOC, 1 << 20)
        + HEAP_UCODE_RECLAIM;
    let heap = if heap < HEAP_MIN_MB << 20 {
        HEAP_MIN_MB << 20
    } else {
        heap
    };
    if heap > HEAP_MAX_MB << 20 {
        HEAP_MAX_MB << 20
    } else {
        heap
    }
}

// ---- ucodes_<family>.bin (bin_data_pvt.h BINDATA_UCODES_BIN_HEADER) ----

/// 'NVUCODES'.
pub const UCODES_MAGIC: u64 = 0x5345_444f_4355_564e;

/// The ucodes file's header: (`version`, `numEntries`, `fingerprint`), or `None` without the magic. For logs only:
/// NVIDIA's kernel side (`osinit.c`, `kgspPrepareForBootstrap`) requires the file but never reads it; GSP-RM
/// parses it and checks that it pairs with its own image.
pub fn ucodes_header(bin: &[u8]) -> Option<(u32, u32, u64)> {
    let magic = crate::gpu::ga10x_gsp::rd64(bin, 0).ok()?;
    if magic != UCODES_MAGIC {
        return None;
    }
    Some((
        rd32(bin, 8).ok()?,
        rd32(bin, 12).ok()?,
        crate::gpu::ga10x_gsp::rd64(bin, 16).ok()?,
    ))
}

// ---- GspFwWprMetaV1 (gsp_fw_wpr_meta_v1.h) ----

/// `kgspPopulateWprMeta_TU102` in 620 adds one store to the 580 sequence: `pagingConfig`, at +0xf2, the bytes
/// 580's `GspFwWprMeta` calls `padding`.
pub fn set_paging_config(m: &mut GspFwWprMeta, paging_config: u16) {
    m.padding = paging_config.to_le_bytes();
}

#[cfg(test)]
#[path = "ga10x_gsp620_vectors.rs"]
pub(crate) mod vectors;

#[cfg(test)]
#[path = "ga10x_gsp620_tests.rs"]
mod tests;
