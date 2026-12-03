extern crate std;

use super::vectors as v;
use super::*;
use std::vec;
use std::vec::Vec;

fn to_bytes(words: &[u64]) -> Vec<u8> {
    words.iter().flat_map(|w| w.to_le_bytes()).collect()
}

fn to_words(bytes: &[u8]) -> Vec<u64> {
    bytes
        .chunks(8)
        .map(|c| u64::from_le_bytes(c.try_into().unwrap()))
        .collect()
}

fn apply(e: &mut Encoder<'_>, op: &v::EncOp) {
    let d32: Vec<u32> = op.data.iter().map(|&x| x as u32).collect();
    let d8: Vec<u8> = op.data.iter().map(|&x| x as u8).collect();
    match op.op {
        0 => e.set_data(op.data[0]),
        1 => e.set_seq32(op.idx, op.key, &d32).unwrap(),
        2 => e.set_seq64(op.idx, op.key, op.data).unwrap(),
        3 => e.set_array64(op.idx, op.key, op.data),
        4 => e.set_array32(op.idx, op.key, &d32),
        5 => e.set_array8(op.idx, op.key, &d8),
        6 => e.set_string8(op.idx, op.key, &d8),
        x => panic!("op {x}"),
    }
}

#[test]
fn encoder_matches_nvidia() {
    assert!(v::ENC.len() > 100);
    for (n, c) in v::ENC.iter().enumerate() {
        let mut buf = to_bytes(&vec![v::FILL; v::BUF_WORDS]);
        let mut e = Encoder::begin(if c.null { None } else { Some(&mut buf) }, c.start, c.limit);
        for op in c.ops {
            apply(&mut e, op);
        }
        assert_eq!(e.end(), c.end, "case {n}: end index");
        if c.null {
            continue;
        }
        let w = to_words(&buf);
        assert_eq!(&w[..c.buf.len()], c.buf, "case {n}: written words");
        assert!(
            w[c.buf.len()..].iter().all(|&x| x == v::FILL),
            "case {n}: wrote past the recorded words"
        );
    }
}

#[test]
fn decoder_matches_nvidia() {
    let (mut ok, mut stopped, mut failed) = (0, 0, 0);
    for (n, c) in v::DEC.iter().enumerate() {
        let kv = to_bytes(c.kv);
        let mut calls = 0u32;
        let mut seen = Vec::new();
        let r = decode(&kv, c.max, |index, key, val| {
            calls += 1;
            let vals: Vec<u64> = (0..val.count).map(|i| val.get(i).unwrap()).collect();
            assert_eq!(val.get(val.count), None);
            if val.ty == VALUE_TYPE_U8 {
                assert_eq!(val.bytes().len(), val.count as usize);
            }
            seen.push((index, key, val.ty, val.count, val.decode_index, vals));
            calls != c.stop_at
        });
        let want: Vec<_> = c
            .calls
            .iter()
            .map(|k| {
                (
                    k.index,
                    k.key,
                    k.ty,
                    k.count,
                    k.decode_index,
                    k.vals.to_vec(),
                )
            })
            .collect();
        assert_eq!(seen, want, "case {n}: handler calls");
        assert_eq!(
            r.map_or_else(|e| e.nv_status(), |()| 0),
            c.status,
            "case {n}: status"
        );
        match r {
            Ok(()) if c.stop_at != 0 && calls == c.stop_at => stopped += 1,
            Ok(()) => ok += 1,
            Err(_) => failed += 1,
        }
    }
    // The vectors exercise every outcome.
    assert!(
        ok > 20 && stopped > 10 && failed > 50,
        "{ok} {stopped} {failed}"
    );
}

#[test]
fn short_buffer_is_refused() {
    assert_eq!(
        decode(&[0u8; 15], 2, |_, _, _| true),
        Err(DecodeError::InvalidArgument)
    );
    assert_eq!(decode(&[], 0, |_, _, _| true), Ok(()));
}

#[test]
fn seq_lengths_outside_the_macros_are_refused() {
    let mut buf = [0u8; 64];
    let mut e = Encoder::begin(Some(&mut buf), 0, 8);
    assert_eq!(e.set_seq32(0, 1, &[]), Err(BadSeqLen));
    assert_eq!(e.set_seq64(0, 1, &[1, 2, 3, 4, 5]), Err(BadSeqLen));
    assert_eq!(e.end(), 0);
}

#[test]
fn round_trip_reads_back_typed_values() {
    let mut buf = [0u8; 256];
    let mut e = Encoder::begin(Some(&mut buf), 0, 32);
    e.set_seq32(0, 0x10, &[7]).unwrap();
    e.set_seq64(2, 0x20, &[1 << 40, 5]).unwrap();
    e.set_string8(0, 0x30, b"AD107\0junk");
    e.set_array32(0, 0x40, &[1, 2, 3]);
    assert!(e.fitted());
    let end = e.end() as u32;
    let mut got = Vec::new();
    decode(&buf, end, |i, k, val| {
        match k {
            0x10 => got.push((i, k, val.single(VALUE_TYPE_U32).unwrap())),
            0x20 | 0x21 => got.push((i, k, val.single(VALUE_TYPE_U64).unwrap())),
            0x30 => {
                assert_eq!(val.bytes(), b"AD107\0");
                got.push((i, k, 0));
            }
            0x40 => got.push((i, k, val.get(2).unwrap())),
            _ => panic!("key {k:#x}"),
        }
        true
    })
    .unwrap();
    assert_eq!(
        got,
        [
            (0, 0x10, 7),
            (2, 0x20, 1 << 40),
            (2, 0x21, 5),
            (0, 0x30, 0),
            (0, 0x40, 3)
        ]
    );
}
