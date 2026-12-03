/*
 * Runs NVIDIA's msgq v2 (open-gpu-kernel-modules 620.73.04, src/nvidia/src/libraries/msgq/msgq.c, compiled
 * unmodified next to this file by tools/oracle_ga10x_gsp620.py) through scripted scenarios and prints one line per
 * call: the register value the call would read, what it returned, how many times it read the register, what it
 * wrote, and the queue state afterwards. src/nvidia/src/gpu/ga10x_gsp620_tests.rs replays the same calls on
 * TxRing / RxRing / rx_link / MsgqTxHeader::create and compares every field.
 *
 * Output lines:
 *   C <size> <msgSize> <hdrAlign> <entryAlign> <ret> <msgCount> <entryOff>      msgqTxCreate
 *   L <their size> <msgSize> <entryOff> <versionMajor> <msgCount> <ret>        msgqRxLink (size 0x8000, msgSize 0x1000)
 *   T <op> <n> <reg> <ret> <reads> <wrote> <wp> <rp> <free>                     tx ops
 *   R <op> <n> <reg> <ret> <reads> <wrote> <wp> <rp> <avail>                    rx ops
 * op: 0 = GetFreeSpace / GetReadAvailable, 1 = GetWriteBuffer / GetReadBuffer (ret = slot or -1),
 *     2 = SubmitBuffers / MarkConsumed (ret = 0 / -1), 3 = reset all pointers to <reg> (start value).
 * wrote: the last value written to the queue's own register by this call, or -1.
 */
#include <stdio.h>
#include <string.h>
#include "msgq/msgq.h"
#include "msgq/msgq_priv.h"

static NvU32 g_reg;
static int g_reads;
static long long g_wrote;

NvU32 osGpuReadReg032(OBJGPU *pGpu, NvU32 addr) { (void)pGpu; (void)addr; g_reads++; return g_reg; }
void osGpuWriteReg032(OBJGPU *pGpu, NvU32 addr, NvU32 v) { (void)pGpu; (void)addr; g_wrote = v; }

static NvU64 g_lcg = 0x620737304ULL;
static NvU32 rnd(void)
{
    g_lcg = g_lcg * 6364136223846793005ULL + 1442695040888963407ULL;
    return (NvU32)(g_lcg >> 33);
}

#define QSIZE 0x8000u
#define MSIZE 0x1000u
static NvU8 txStore[QSIZE] __attribute__((aligned(4096)));
static NvU8 rxStore[QSIZE] __attribute__((aligned(4096)));
static NvU8 peerStore[QSIZE] __attribute__((aligned(4096)));
static NvU64 metaA[64], metaB[64], metaC[64];

/* A register value around `base`: often plausible, sometimes 0, sometimes anything. */
static NvU32 pick(NvU32 base, NvU32 count)
{
    NvU32 r = rnd() % 10;
    if (r < 6)
        return base + (rnd() % (count + 2)) - 1;
    if (r < 8)
        return 0;
    return rnd() * 2654435761u;
}

static void create_cases(void)
{
    static const unsigned c[][4] = {
        {0x40000, 0x1000, 4, 12}, {0x80000, 0x1000, 4, 12}, {0x8000, 0x1000, 3, 12}, {0x1000, 0x1000, 4, 12},
        {0x2000, 0x1000, 4, 12},  {0x2000, 15, 4, 12},      {0x2000, 16, 4, 12},     {0x10, 0x20, 4, 12},
        {0x2000, 0x1000, 2, 12},  {0x2000, 0x1000, 13, 12}, {0x2000, 0x1000, 4, 2},  {0x2000, 0x1000, 4, 13},
        {0x2000, 0x100, 4, 3},    {0x2000, 0x100, 4, 5},    {0x2000, 0x100, 4, 6},   {0x1028, 0x1000, 4, 3},
        {0x1027, 0x1000, 4, 3},   {0x40, 0x10, 12, 3},      {0x30, 0x10, 4, 3},      {0x2f, 0x10, 4, 3},
    };
    for (unsigned i = 0; i < sizeof c / sizeof c[0]; i++) {
        msgqHandle h;
        msgqInit(&h, metaC);
        int ret = msgqTxCreate(h, txStore, c[i][0], c[i][1], c[i][2], c[i][3], NULL, 0, 4);
        msgqMetadata *m = h;
        printf("C %u %u %u %u %d %u %u\n", c[i][0], c[i][1], c[i][2], c[i][3], ret,
               ret == 0 ? m->tx.msgCount : 0, ret == 0 ? m->tx.entryOff : 0);
    }
}

static void link_case(NvU32 size, NvU32 entryOff, NvU16 vmaj, NvU32 count, NvU32 msgSize)
{
    msgqHandle h;
    msgqInit(&h, metaB);
    msgqTxCreate(h, txStore, QSIZE, MSIZE, 4, 12, NULL, 0, 4);
    msgqTxHeader *t = (msgqTxHeader *)peerStore;
    memset(t, 0, sizeof *t);
    t->versionMajor = vmaj;
    t->size = size;
    t->msgSize = msgSize;
    t->msgCount = count;
    t->entryOff = entryOff;
    int ret = msgqRxLink(h, peerStore, QSIZE, MSIZE, 0x80, 0x84);
    printf("L %u %u %u %u %u %d\n", size, msgSize, entryOff, vmaj, count, ret);
}

static void link_cases(void)
{
    link_case(QSIZE, 0x1000, 2, 7, MSIZE);  /* good */
    link_case(QSIZE, 0x20, 2, 7, MSIZE);    /* entryOff = 32: count = (0x8000-0x20)/0x1000 = 7 */
    link_case(QSIZE, 0x1f, 2, 7, MSIZE);    /* entryOff < 32 */
    link_case(QSIZE, 0x7001, 2, 0, MSIZE);  /* entryOff > size - msgSize */
    link_case(QSIZE, 0x7000, 2, 1, MSIZE);  /* entryOff = size - msgSize */
    link_case(0x4000, 0x1000, 2, 3, MSIZE); /* size mismatch */
    link_case(QSIZE, 0x1000, 2, 7, 0x800);  /* msgSize mismatch */
    link_case(QSIZE, 0x1000, 1, 7, MSIZE);  /* 580-style version */
    link_case(QSIZE, 0x1000, 3, 7, MSIZE);
    link_case(QSIZE, 0x1000, 2, 8, MSIZE);  /* count mismatch */
    link_case(QSIZE, 0x1000, 2, 6, MSIZE);
}

static void tx_line(int op, unsigned n, NvU32 reg, long long ret, msgqMetadata *m)
{
    printf("T %d %u %u %lld %d %lld %u %u %u\n", op, n, reg, ret, g_reads, g_wrote, m->txWritePtr, m->txReadPtr,
           m->txFree);
}

static void rx_line(int op, unsigned n, NvU32 reg, long long ret, msgqMetadata *m)
{
    printf("R %d %u %u %lld %d %lld %u %u %u\n", op, n, reg, ret, g_reads, g_wrote, m->rxWritePtr, m->rxReadPtr,
           m->rxAvail);
}

static void ring_cases(void)
{
    static const NvU32 starts[] = {0, 0xfffffff8u, 0x7ffffffcu, 0xfffffffeu};
    msgqHandle h;
    msgqInit(&h, metaA);
    msgqTxCreate(h, txStore, QSIZE, MSIZE, 4, 12, NULL, 0, 4);
    {
        msgqHandle p;
        msgqInit(&p, metaC);
        msgqTxCreate(p, peerStore, QSIZE, MSIZE, 4, 12, NULL, 0, 4);
    }
    msgqRxLink(h, peerStore, QSIZE, MSIZE, 0x80, 0x84);
    msgqMetadata *m = h;
    NvU32 count = m->tx.msgCount;

    for (unsigned s = 0; s < sizeof starts / sizeof starts[0]; s++) {
        NvU32 st = starts[s];
        m->txWritePtr = st; m->txReadPtr = st; m->txFree = count;
        m->rxWritePtr = st; m->rxReadPtr = st; m->rxAvail = 0;
        g_reads = 0; g_wrote = -1;
        tx_line(3, 0, st, 0, m);
        rx_line(3, 0, st, 0, m);
        for (int i = 0; i < 400; i++) {
            int op = rnd() % 3;
            unsigned n = rnd() % (count + 2);
            long long ret;
            /* tx: GSP-RM's read pointer trails our write pointer */
            g_reg = pick(m->txWritePtr - (rnd() % (count + 1)), count);
            g_reads = 0; g_wrote = -1;
            if (op == 0) {
                ret = msgqTxGetFreeSpace(h);
            } else if (op == 1) {
                NvU8 *p = msgqTxGetWriteBuffer(h, n);
                ret = p ? (long long)((p - m->pOurEntries) / MSIZE) : -1;
            } else {
                ret = msgqTxSubmitBuffers(h, n);
            }
            tx_line(op, n, g_reg, ret, m);
            /* rx: GSP-RM's write pointer leads our read pointer */
            op = rnd() % 3;
            n = rnd() % (count + 2);
            g_reg = pick(m->rxReadPtr + (rnd() % (count + 1)), count);
            g_reads = 0; g_wrote = -1;
            if (op == 0) {
                ret = msgqRxGetReadAvailable(h);
            } else if (op == 1) {
                const NvU8 *p = msgqRxGetReadBuffer(h, n);
                ret = p ? (long long)((p - m->pTheirEntries) / MSIZE) : -1;
            } else {
                ret = msgqRxMarkConsumed(h, n);
            }
            rx_line(op, n, g_reg, ret, m);
        }
    }
}

int main(void)
{
    create_cases();
    link_cases();
    ring_cases();
    return 0;
}
