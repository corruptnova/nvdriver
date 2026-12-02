/*
 * Runs NVIDIA's NVKV encoder (the inline helpers of src/nvidia/inc/libraries/nvkv/nvkv.h, open-gpu-kernel-modules
 * 620.73.04) and decoder (src/nvidia/src/libraries/nvkv/nvkv.c, compiled unmodified next to this file by
 * tools/oracle_nvkv620.py) over scripted and pseudo-random cases, and prints what they wrote and decoded.
 * src/nvidia/src/gpu/nvkv_tests.rs replays every case on the Rust `nvkv` module and compares.
 *
 * The encoder ops follow the NVKV_SET_* macros (a SEQ32 of one value is an IMM32, of three values a SEQ32_4U with
 * a zero fourth word), calling the same inline helpers the macros call.
 *
 * Output lines:
 *   E <null> <start> <limit> <nops>                     encoder case: NVKV_BEGIN(null ? NULL : buf, start, limit)
 *   O <op> <idx> <key> <n> <d0> ... <d(n-1)>            one op (see OP_*); n data values
 *   B <endIndex> <nwords> <w0> ...                      NVKV_END() and the buffer (BUF_WORDS words, prefilled
 *                                                       with FILL), or nwords 0 for a NULL buffer
 *   D <maxCount> <stopAt> <nwords> <w0> ...             decoder case: nvkvDecode(buf, maxCount); the handler
 *                                                       returns NV_FALSE on call number stopAt (1-based; 0 = never)
 *   K <index> <key> <type> <count> <decodeIndex> <v0> ...   one handler call; count values (bytes for type U8)
 *   S <status>                                           nvkvDecode's return value
 */
#include <stdio.h>
#include <string.h>
#include "nvkv/nvkv.h"

#define BUF_WORDS 256u
#define FILL 0xA5A5A5A5A5A5A5A5ULL

enum { OP_DATA, OP_SEQ32, OP_SEQ64, OP_ARRAY64, OP_ARRAY32, OP_ARRAY8, OP_STRING8 };

static NvU64 g_lcg = 0x0620737304ULL;
static NvU32 rnd(void)
{
    g_lcg = g_lcg * 6364136223846793005ULL + 1442695040888963407ULL;
    return (NvU32)(g_lcg >> 33);
}
static NvU64 rnd64(void) { NvU64 h = rnd(); return (h << 32) | rnd(); }

typedef struct { int op; NvU64 idx, key; NvU32 n; NvU64 d[24]; } Op;

static void apply(NVKVContext *c, const Op *o)
{
    NvU32 a32[24];
    NvU8 a8[24];
    for (NvU32 i = 0; i < o->n; i++) { a32[i] = (NvU32)o->d[i]; a8[i] = (NvU8)o->d[i]; }
    switch (o->op)
    {
        case OP_DATA:  nvkvSetData(c, o->d[0]); break;
        case OP_SEQ32: /* NVKV_SET_SEQ32_{1,2,3,4}U */
            if (o->n == 1) nvkvSetImm32(c, o->idx, o->key, a32[0]);
            else if (o->n == 2) nvkvSetSeq32_2U(c, o->idx, o->key, a32[0], a32[1], 2);
            else if (o->n == 3) nvkvSetSeq32_4U(c, o->idx, o->key, a32[0], a32[1], a32[2], 0, 3);
            else nvkvSetSeq32_4U(c, o->idx, o->key, a32[0], a32[1], a32[2], a32[3], 4);
            break;
        case OP_SEQ64: /* NVKV_SET_SEQ64_{1,2,3,4}U */
            if (o->n == 1) nvkvSetSeq64_1U(c, o->idx, o->key, o->d[0]);
            else if (o->n == 2) nvkvSetSeq64_2U(c, o->idx, o->key, o->d[0], o->d[1]);
            else if (o->n == 3) nvkvSetSeq64_3U(c, o->idx, o->key, o->d[0], o->d[1], o->d[2]);
            else nvkvSetSeq64_4U(c, o->idx, o->key, o->d[0], o->d[1], o->d[2], o->d[3]);
            break;
        case OP_ARRAY64: nvkvSetArray64(c, o->idx, o->key, o->d, o->n); break;
        case OP_ARRAY32: nvkvSetArray32(c, o->idx, o->key, a32, o->n); break;
        case OP_ARRAY8:  nvkvSetArray8(c, o->idx, o->key, a8, o->n); break;
        case OP_STRING8: nvkvSetString8(c, o->idx, o->key, a8, o->n); break; /* maxLength = n */
    }
}

static void random_op(Op *o)
{
    memset(o, 0, sizeof(*o));
    o->op = (int)(rnd() % 7);
    NvU32 r = rnd() % 8;
    o->idx = r < 5 ? 0 : (r < 7 ? rnd() % 0x1000 : rnd64());      /* sometimes past 12 bits: masked */
    r = rnd() % 8;
    o->key = r < 6 ? rnd() % 0x10000 : rnd64();                    /* sometimes past 16 bits: masked */
    switch (o->op)
    {
        case OP_DATA: o->n = 1; break;
        case OP_SEQ32: case OP_SEQ64: o->n = 1 + rnd() % 4; break;
        default: o->n = rnd() % 20; break;
    }
    for (NvU32 i = 0; i < o->n; i++)
    {
        NvU32 k = rnd() % 4;
        o->d[i] = k == 0 ? 0 : (k == 1 ? rnd() : rnd64());
    }
    if (o->op == OP_STRING8)
    {
        for (NvU32 i = 0; i < o->n; i++)
            o->d[i] = 1 + rnd() % 255;
        if (o->n > 0 && rnd() % 2)
            o->d[rnd() % o->n] = 0; /* a terminator inside maxLength */
    }
}

static NvU64 g_buf[BUF_WORDS + 8];

static void print_op(const Op *o)
{
    printf("O %d %llu %llu %u", o->op, (unsigned long long)o->idx, (unsigned long long)o->key, o->n);
    for (NvU32 i = 0; i < o->n; i++)
        printf(" %llu", (unsigned long long)o->d[i]);
    printf("\n");
}

/* Returns the end index; leaves the buffer in g_buf. */
static NvU64 enc_case(int null, NvU64 start, NvU64 limit, const Op *ops, NvU32 nops)
{
    for (NvU32 i = 0; i < BUF_WORDS + 8; i++)
        g_buf[i] = FILL;
    printf("E %d %llu %llu %u\n", null, (unsigned long long)start, (unsigned long long)limit, nops);
    for (NvU32 i = 0; i < nops; i++)
        print_op(&ops[i]);
    NVKVContext c = nvkvBegin(null ? NULL : g_buf, start, limit);
    for (NvU32 i = 0; i < nops; i++)
        apply(&c, &ops[i]);
    NvU64 end = nvkvEnd(&c);
    printf("B %llu %u", (unsigned long long)end, null ? 0 : BUF_WORDS);
    if (!null)
        for (NvU32 i = 0; i < BUF_WORDS; i++)
            printf(" %llu", (unsigned long long)g_buf[i]);
    printf("\n");
    return end;
}

static NvU32 g_calls, g_stop_at;

static NvBool handler(const NvU64 keyIndex, const NvU64 key, const NVKVValue *v, void *ctx)
{
    (void)ctx;
    g_calls++;
    printf("K %llu %llu %u %u %llu", (unsigned long long)keyIndex, (unsigned long long)key, v->valueType,
           v->valueCount, (unsigned long long)v->decodeIndex);
    for (NvU32 i = 0; i < v->valueCount; i++)
    {
        unsigned long long x = v->valueType == NVKV_VALUE_TYPE_U8 ? v->valueData.pU8[i]
                             : v->valueType == NVKV_VALUE_TYPE_U32 ? v->valueData.pU32[i] : v->valueData.pU64[i];
        printf(" %llu", x);
    }
    printf("\n");
    return g_calls == g_stop_at ? NV_FALSE : NV_TRUE;
}

static void dec_case(const NvU64 *kv, NvU32 nwords, NvU32 maxCount, NvU32 stopAt)
{
    printf("D %u %u %u", maxCount, stopAt, nwords);
    for (NvU32 i = 0; i < nwords; i++)
        printf(" %llu", (unsigned long long)kv[i]);
    printf("\n");
    g_calls = 0;
    g_stop_at = stopAt;
    NV_STATUS s = nvkvDecode(handler, nwords ? kv : NULL, maxCount, NULL);
    printf("S %u\n", s);
}

static NvU64 g_dec[BUF_WORDS + 8];

int main(void)
{
    Op ops[24];

    /* Fixed encoder cases: one of each op at index 0, plenty of room. */
    static const NvU64 str[] = {'R', 'T', 'X', ' ', '4', '0', '9', '0', 0, 'z'};
    Op fixed[] = {
        {OP_DATA, 0, 0, 1, {0x1122334455667788ULL}},
        {OP_SEQ32, 0, 0x10, 1, {0xdeadbeef}},
        {OP_SEQ32, 3, 0x20, 2, {1, 2}},
        {OP_SEQ32, 0, 0x30, 3, {1, 2, 3}},
        {OP_SEQ32, 0xfff, 0xffff, 4, {1, 2, 3, 0xffffffff}},
        {OP_SEQ64, 0, 0x40, 1, {0x0123456789abcdefULL}},
        {OP_SEQ64, 0, 0x50, 4, {1, 2, 3, 4}},
        {OP_ARRAY64, 0, 0x60, 0, {0}},
        {OP_ARRAY64, 1, 0x61, 3, {7, 8, 9}},
        {OP_ARRAY32, 0, 0x70, 3, {7, 8, 9}},
        {OP_ARRAY32, 0, 0x71, 0, {0}},
        {OP_ARRAY8, 0, 0x80, 9, {1, 2, 3, 4, 5, 6, 7, 8, 9}},
        {OP_ARRAY8, 0, 0x81, 8, {1, 2, 3, 4, 5, 6, 7, 8}},
        {OP_STRING8, 0, 0x90, 10, {0}},
        {OP_STRING8, 0, 0x91, 8, {0}},
        {OP_STRING8, 0, 0x92, 0, {0}},
        {OP_SEQ32, 0x1000, 0x10000, 1, {5}},              /* idx and key masked */
    };
    for (NvU32 i = 0; i < 10; i++)
    {
        fixed[13].d[i] = str[i];
        if (i < 8) fixed[14].d[i] = str[i];
    }
    NvU32 nfixed = sizeof(fixed) / sizeof(fixed[0]);
    enc_case(0, 0, BUF_WORDS, fixed, nfixed);
    NvU64 end = enc_case(0, 0, BUF_WORDS, fixed, nfixed);
    memcpy(g_dec, g_buf, sizeof(g_dec));
    dec_case(g_dec, (NvU32)end, (NvU32)end, 0);
    enc_case(1, 0, BUF_WORDS, fixed, nfixed);
    /* Every limit around each op boundary: partial writes. */
    for (NvU64 lim = 0; lim <= end + 1 && lim <= BUF_WORDS; lim++)
        enc_case(0, 0, lim, fixed, nfixed);
    enc_case(0, 5, 40, fixed, nfixed);
    enc_case(0, 300, BUF_WORDS, fixed, 3);  /* start past the limit: nothing written */

    /* Random encoder cases, each decoded whole, truncated and with a stop. */
    for (NvU32 c = 0; c < 120; c++)
    {
        NvU32 nops = 1 + rnd() % 12;
        for (NvU32 i = 0; i < nops; i++)
            random_op(&ops[i]);
        NvU64 start = rnd() % 4 == 0 ? rnd() % 8 : 0;
        NvU64 limit = rnd() % 3 == 0 ? rnd() % BUF_WORDS : BUF_WORDS;
        end = enc_case(rnd() % 10 == 0, start, limit, ops, nops);
        if (end > BUF_WORDS || limit < BUF_WORDS)
            continue;
        memcpy(g_dec, g_buf, sizeof(g_dec));
        dec_case(g_dec, (NvU32)end, (NvU32)end, 0);
        if (end > 1)
            dec_case(g_dec, (NvU32)end, (NvU32)(end - 1 - rnd() % 2), 0);
        dec_case(g_dec, (NvU32)end, (NvU32)end, 1 + rnd() % 6);
    }

    /* Random words: invalid opcodes, huge counts, zero counts. */
    for (NvU32 c = 0; c < 150; c++)
    {
        NvU32 n = rnd() % 24;
        for (NvU32 i = 0; i < n; i++)
        {
            NvU64 op = rnd() % 8;
            NvU64 cnt = rnd() % 4 == 0 ? rnd() : rnd() % 12;
            g_dec[i] = rnd() % 3 == 0 ? rnd64()
                     : (cnt << 32) | (op << 28) | ((NvU64)(rnd() % 0x1000) << 16) | (rnd() % 0x10000);
        }
        dec_case(g_dec, n, n, rnd() % 5 == 0 ? 1 + rnd() % 4 : 0);
    }
    dec_case(g_dec, 0, 0, 0);
    return 0;
}
