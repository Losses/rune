use super::*;
use crate::causal::Context;
use serde::ser::{
    self, Serialize, SerializeMap, SerializeSeq, SerializeStruct, SerializeStructVariant,
    SerializeTuple, SerializeTupleStruct, SerializeTupleVariant, Serializer,
};
use serde_json::{Value, json};
use std::collections::{self, BTreeMap};
use std::fmt;
use std::io::Write as _;
fn err<E: fmt::Display>(e: E) -> SyncError {
    SyncError::Storage(e.to_string())
}
fn valid_tag(s: &str) -> Result<()> {
    if s.is_empty() || s.len() > MAX_TAG_BYTES {
        Err(SyncError::Invalid("invalid tag".into()))
    } else {
        Ok(())
    }
}
pub fn validate_model<M: SyncModel>() -> Result<()> {
    valid_tag(M::model_id())?;
    valid_tag(M::schema_id())?;
    let all = M::collections();
    if all.is_empty() || all.len() > MAX_COLLECTIONS {
        return Err(SyncError::Invalid("invalid collection registry".into()));
    }
    if all.len() <= 32 {
        let mut seen: [&str; 32] = [""; 32];
        for (idx, c) in all.into_iter().enumerate() {
            let tag = M::collection_tag(&c);
            valid_tag(tag)?;
            if seen[..idx].contains(&tag) || M::collection_from_tag(tag) != Some(c) {
                return Err(SyncError::Invalid("non-bijective collection tag".into()));
            }
            seen[idx] = tag;
        }
    } else {
        let mut tags = collections::BTreeSet::new();
        for c in all {
            let tag = M::collection_tag(&c);
            valid_tag(tag)?;
            if !tags.insert(tag) || M::collection_from_tag(tag) != Some(c) {
                return Err(SyncError::Invalid("non-bijective collection tag".into()));
            }
        }
    }
    Ok(())
}
fn sorted_json(v: &Value, out: &mut Vec<u8>) -> Result<()> {
    match v {
        Value::Object(m) => {
            out.push(b'{');
            let mut keys: Vec<_> = m.keys().collect();
            keys.sort_unstable();
            for (i, k) in keys.iter().enumerate() {
                if i > 0 {
                    out.push(b',')
                }
                write_json_str(out, k)?;
                out.push(b':');
                sorted_json(&m[*k], out)?;
            }
            out.push(b'}');
        }
        Value::Array(a) => {
            out.push(b'[');
            for (i, v) in a.iter().enumerate() {
                if i > 0 {
                    out.push(b',')
                }
                sorted_json(v, out)?;
            }
            out.push(b']');
        }
        _ => serde_json::to_writer(out, v).map_err(err)?,
    }
    Ok(())
}
fn encode(v: &Value) -> Result<Vec<u8>> {
    let mut out = Vec::new();
    sorted_json(v, &mut out)?;
    Ok(out)
}
fn write_json_str(out: &mut Vec<u8>, s: &str) -> Result<()> {
    if s.bytes().all(|b| b >= 0x20 && b != b'"' && b != b'\\') {
        out.reserve(s.len() + 2);
        out.push(b'"');
        out.extend_from_slice(s.as_bytes());
        out.push(b'"');
        Ok(())
    } else {
        serde_json::to_writer(out, s).map_err(err)
    }
}
fn write_uuid_json(out: &mut Vec<u8>, id: Uuid) {
    let mut buf = [0u8; 36];
    let text = id.hyphenated().encode_lower(&mut buf);
    out.reserve(38);
    out.push(b'"');
    out.extend_from_slice(text.as_bytes());
    out.push(b'"');
}
fn write_u64(out: &mut Vec<u8>, mut n: u64) {
    let mut buf = [0u8; 20];
    let mut idx = buf.len();
    loop {
        idx -= 1;
        buf[idx] = b'0' + (n % 10) as u8;
        n /= 10;
        if n == 0 {
            break;
        }
    }
    out.extend_from_slice(&buf[idx..]);
}
fn write_hex_bytes(out: &mut Vec<u8>, bytes: &[u8]) {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    out.reserve(bytes.len() * 2);
    for &b in bytes {
        out.push(HEX[(b >> 4) as usize]);
        out.push(HEX[(b & 0x0f) as usize]);
    }
}

#[derive(Debug)]
struct SerError(String);
impl fmt::Display for SerError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}
impl std::error::Error for SerError {}
impl ser::Error for SerError {
    fn custom<T: fmt::Display>(msg: T) -> Self {
        Self(msg.to_string())
    }
}

struct CanonicalSerializer<'a> {
    out: &'a mut Vec<u8>,
}

struct CanonicalSeq<'a> {
    out: &'a mut Vec<u8>,
    first: bool,
}
impl SerializeSeq for CanonicalSeq<'_> {
    type Ok = ();
    type Error = SerError;
    fn serialize_element<T: ?Sized + Serialize>(&mut self, value: &T) -> StdResult<(), SerError> {
        if !self.first {
            self.out.push(b',');
        }
        self.first = false;
        value.serialize(CanonicalSerializer { out: self.out })
    }
    fn end(self) -> StdResult<(), SerError> {
        self.out.push(b']');
        Ok(())
    }
}
impl SerializeTuple for CanonicalSeq<'_> {
    type Ok = ();
    type Error = SerError;
    fn serialize_element<T: ?Sized + Serialize>(&mut self, value: &T) -> StdResult<(), SerError> {
        SerializeSeq::serialize_element(self, value)
    }
    fn end(self) -> StdResult<(), SerError> {
        SerializeSeq::end(self)
    }
}
impl SerializeTupleStruct for CanonicalSeq<'_> {
    type Ok = ();
    type Error = SerError;
    fn serialize_field<T: ?Sized + Serialize>(&mut self, value: &T) -> StdResult<(), SerError> {
        SerializeSeq::serialize_element(self, value)
    }
    fn end(self) -> StdResult<(), SerError> {
        SerializeSeq::end(self)
    }
}

struct CanonicalTupleVariant<'a> {
    out: &'a mut Vec<u8>,
    first: bool,
}
impl SerializeTupleVariant for CanonicalTupleVariant<'_> {
    type Ok = ();
    type Error = SerError;
    fn serialize_field<T: ?Sized + Serialize>(&mut self, value: &T) -> StdResult<(), SerError> {
        if !self.first {
            self.out.push(b',');
        }
        self.first = false;
        value.serialize(CanonicalSerializer { out: self.out })
    }
    fn end(self) -> StdResult<(), SerError> {
        self.out.extend_from_slice(b"]}");
        Ok(())
    }
}

struct CanonicalStruct<'a> {
    out: &'a mut Vec<u8>,
    fields: Vec<(&'static str, Vec<u8>)>,
    close_outer: bool,
}
impl CanonicalStruct<'_> {
    fn write_entries(self) -> StdResult<(), SerError> {
        let mut fields = self.fields;
        // Sort stably so if duplicate keys ever occurred, the last wins like serde_json::Map.
        fields.sort_by_key(|(k, _)| *k);
        self.out.push(b'{');
        let mut wrote = false;
        for i in 0..fields.len() {
            if i + 1 < fields.len() && fields[i].0 == fields[i + 1].0 {
                continue;
            }
            if wrote {
                self.out.push(b',');
            }
            wrote = true;
            write_json_str(self.out, fields[i].0).map_err(|e| SerError(e.to_string()))?;
            self.out.push(b':');
            self.out.extend_from_slice(&fields[i].1);
        }
        self.out.push(b'}');
        if self.close_outer {
            self.out.push(b'}');
        }
        Ok(())
    }
}
impl SerializeStruct for CanonicalStruct<'_> {
    type Ok = ();
    type Error = SerError;
    fn serialize_field<T: ?Sized + Serialize>(
        &mut self,
        key: &'static str,
        value: &T,
    ) -> StdResult<(), SerError> {
        let mut buf = Vec::new();
        value.serialize(CanonicalSerializer { out: &mut buf })?;
        self.fields.push((key, buf));
        Ok(())
    }
    fn end(self) -> StdResult<(), SerError> {
        self.write_entries()
    }
}
impl SerializeStructVariant for CanonicalStruct<'_> {
    type Ok = ();
    type Error = SerError;
    fn serialize_field<T: ?Sized + Serialize>(
        &mut self,
        key: &'static str,
        value: &T,
    ) -> StdResult<(), SerError> {
        SerializeStruct::serialize_field(self, key, value)
    }
    fn end(self) -> StdResult<(), SerError> {
        self.write_entries()
    }
}

struct SingleKeyMap<'a, T: ?Sized>(&'a T);
impl<T: ?Sized + Serialize> Serialize for SingleKeyMap<'_, T> {
    fn serialize<S: Serializer>(&self, serializer: S) -> StdResult<S::Ok, S::Error> {
        let mut map = serializer.serialize_map(Some(1))?;
        map.serialize_entry(self.0, &())?;
        map.end()
    }
}

struct CanonicalMap<'a> {
    out: &'a mut Vec<u8>,
    next_key: Option<String>,
    entries: BTreeMap<String, Vec<u8>>,
}
impl SerializeMap for CanonicalMap<'_> {
    type Ok = ();
    type Error = SerError;
    fn serialize_key<T: ?Sized + Serialize>(&mut self, key: &T) -> StdResult<(), SerError> {
        // Delegate map-key formatting to serde_json's map-key serializer so every
        // key type (including f32/f64 wrappers) produces the exact same key string
        // as `serde_json::to_value` without widening `f32` map keys to `f64`.
        let Value::Object(map) =
            serde_json::to_value(SingleKeyMap(key)).map_err(|e| SerError(e.to_string()))?
        else {
            return Err(SerError("map key must be a string".into()));
        };
        let Some((key_str, _)) = map.into_iter().next() else {
            return Err(SerError("map key must be a string".into()));
        };
        self.next_key = Some(key_str);
        Ok(())
    }
    fn serialize_value<T: ?Sized + Serialize>(&mut self, value: &T) -> StdResult<(), SerError> {
        let key = self
            .next_key
            .take()
            .ok_or_else(|| SerError("serialize_value called before serialize_key".into()))?;
        let mut buf = Vec::new();
        value.serialize(CanonicalSerializer { out: &mut buf })?;
        self.entries.insert(key, buf);
        Ok(())
    }
    fn end(self) -> StdResult<(), SerError> {
        self.out.push(b'{');
        for (i, (k, v)) in self.entries.into_iter().enumerate() {
            if i > 0 {
                self.out.push(b',');
            }
            write_json_str(self.out, &k).map_err(|e| SerError(e.to_string()))?;
            self.out.push(b':');
            self.out.extend_from_slice(&v);
        }
        self.out.push(b'}');
        Ok(())
    }
}

impl<'a> Serializer for CanonicalSerializer<'a> {
    type Ok = ();
    type Error = SerError;
    type SerializeSeq = CanonicalSeq<'a>;
    type SerializeTuple = CanonicalSeq<'a>;
    type SerializeTupleStruct = CanonicalSeq<'a>;
    type SerializeTupleVariant = CanonicalTupleVariant<'a>;
    type SerializeMap = CanonicalMap<'a>;
    type SerializeStruct = CanonicalStruct<'a>;
    type SerializeStructVariant = CanonicalStruct<'a>;

    fn serialize_bool(self, v: bool) -> StdResult<(), SerError> {
        self.out
            .extend_from_slice(if v { b"true" } else { b"false" });
        Ok(())
    }
    fn serialize_i8(self, v: i8) -> StdResult<(), SerError> {
        self.serialize_i64(i64::from(v))
    }
    fn serialize_i16(self, v: i16) -> StdResult<(), SerError> {
        self.serialize_i64(i64::from(v))
    }
    fn serialize_i32(self, v: i32) -> StdResult<(), SerError> {
        self.serialize_i64(i64::from(v))
    }
    fn serialize_i64(self, v: i64) -> StdResult<(), SerError> {
        write!(self.out, "{v}").map_err(|e| SerError(e.to_string()))
    }
    fn serialize_i128(self, v: i128) -> StdResult<(), SerError> {
        serde_json::to_writer(&mut *self.out, &v).map_err(|e| SerError(e.to_string()))
    }
    fn serialize_u8(self, v: u8) -> StdResult<(), SerError> {
        write_u64(self.out, u64::from(v));
        Ok(())
    }
    fn serialize_u16(self, v: u16) -> StdResult<(), SerError> {
        write_u64(self.out, u64::from(v));
        Ok(())
    }
    fn serialize_u32(self, v: u32) -> StdResult<(), SerError> {
        write_u64(self.out, u64::from(v));
        Ok(())
    }
    fn serialize_u64(self, v: u64) -> StdResult<(), SerError> {
        write_u64(self.out, v);
        Ok(())
    }
    fn serialize_u128(self, v: u128) -> StdResult<(), SerError> {
        serde_json::to_writer(&mut *self.out, &v).map_err(|e| SerError(e.to_string()))
    }
    fn serialize_f32(self, v: f32) -> StdResult<(), SerError> {
        // Preserve the canonical JSON bytes previously produced through `serde_json::Value`
        // (which widens `f32` to `f64`) so mixed-version peers agree on candidate digests.
        serde_json::to_writer(&mut *self.out, &(v as f64)).map_err(|e| SerError(e.to_string()))
    }
    fn serialize_f64(self, v: f64) -> StdResult<(), SerError> {
        serde_json::to_writer(&mut *self.out, &v).map_err(|e| SerError(e.to_string()))
    }
    fn serialize_char(self, v: char) -> StdResult<(), SerError> {
        let mut buf = [0u8; 4];
        self.serialize_str(v.encode_utf8(&mut buf))
    }
    fn serialize_str(self, v: &str) -> StdResult<(), SerError> {
        write_json_str(self.out, v).map_err(|e| SerError(e.to_string()))
    }
    fn serialize_bytes(self, v: &[u8]) -> StdResult<(), SerError> {
        self.out.push(b'[');
        for (i, &b) in v.iter().enumerate() {
            if i > 0 {
                self.out.push(b',');
            }
            write_u64(self.out, u64::from(b));
        }
        self.out.push(b']');
        Ok(())
    }
    fn serialize_none(self) -> StdResult<(), SerError> {
        self.out.extend_from_slice(b"null");
        Ok(())
    }
    fn serialize_some<T: ?Sized + Serialize>(self, value: &T) -> StdResult<(), SerError> {
        value.serialize(self)
    }
    fn serialize_unit(self) -> StdResult<(), SerError> {
        self.out.extend_from_slice(b"null");
        Ok(())
    }
    fn serialize_unit_struct(self, _name: &'static str) -> StdResult<(), SerError> {
        self.serialize_unit()
    }
    fn serialize_unit_variant(
        self,
        _name: &'static str,
        _variant_index: u32,
        variant: &'static str,
    ) -> StdResult<(), SerError> {
        self.serialize_str(variant)
    }
    fn serialize_newtype_struct<T: ?Sized + Serialize>(
        self,
        _name: &'static str,
        value: &T,
    ) -> StdResult<(), SerError> {
        value.serialize(self)
    }
    fn serialize_newtype_variant<T: ?Sized + Serialize>(
        self,
        _name: &'static str,
        _variant_index: u32,
        variant: &'static str,
        value: &T,
    ) -> StdResult<(), SerError> {
        self.out.push(b'{');
        write_json_str(self.out, variant).map_err(|e| SerError(e.to_string()))?;
        self.out.push(b':');
        value.serialize(CanonicalSerializer { out: self.out })?;
        self.out.push(b'}');
        Ok(())
    }
    fn serialize_seq(self, _len: Option<usize>) -> StdResult<Self::SerializeSeq, SerError> {
        self.out.push(b'[');
        Ok(CanonicalSeq {
            out: self.out,
            first: true,
        })
    }
    fn serialize_tuple(self, len: usize) -> StdResult<Self::SerializeTuple, SerError> {
        self.serialize_seq(Some(len))
    }
    fn serialize_tuple_struct(
        self,
        _name: &'static str,
        len: usize,
    ) -> StdResult<Self::SerializeTupleStruct, SerError> {
        self.serialize_seq(Some(len))
    }
    fn serialize_tuple_variant(
        self,
        _name: &'static str,
        _variant_index: u32,
        variant: &'static str,
        _len: usize,
    ) -> StdResult<Self::SerializeTupleVariant, SerError> {
        self.out.push(b'{');
        write_json_str(self.out, variant).map_err(|e| SerError(e.to_string()))?;
        self.out.extend_from_slice(b":[");
        Ok(CanonicalTupleVariant {
            out: self.out,
            first: true,
        })
    }
    fn serialize_map(self, _len: Option<usize>) -> StdResult<Self::SerializeMap, SerError> {
        Ok(CanonicalMap {
            out: self.out,
            next_key: None,
            entries: BTreeMap::new(),
        })
    }
    fn serialize_struct(
        self,
        _name: &'static str,
        len: usize,
    ) -> StdResult<Self::SerializeStruct, SerError> {
        Ok(CanonicalStruct {
            out: self.out,
            fields: Vec::with_capacity(len),
            close_outer: false,
        })
    }
    fn serialize_struct_variant(
        self,
        _name: &'static str,
        _variant_index: u32,
        variant: &'static str,
        len: usize,
    ) -> StdResult<Self::SerializeStructVariant, SerError> {
        self.out.push(b'{');
        write_json_str(self.out, variant).map_err(|e| SerError(e.to_string()))?;
        self.out.push(b':');
        Ok(CanonicalStruct {
            out: self.out,
            fields: Vec::with_capacity(len),
            close_outer: true,
        })
    }
}

fn write_canonical_value<T: Serialize>(value: &T, out: &mut Vec<u8>) -> Result<()> {
    value.serialize(CanonicalSerializer { out }).map_err(err)
}

/// Measure the compact JSON byte length of a value without allocating a buffer.
pub fn json_byte_len<T: Serialize>(value: &T) -> Result<u64> {
    struct ByteCounter(u64);
    impl std::io::Write for ByteCounter {
        fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
            self.0 = self.0.saturating_add(buf.len() as u64);
            Ok(buf.len())
        }
        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }
    let mut counter = ByteCounter(0);
    serde_json::to_writer(&mut counter, value).map_err(err)?;
    Ok(counter.0)
}

fn hex(d: &Digest) -> String {
    let mut out = Vec::with_capacity(64);
    write_hex_bytes(&mut out, d);
    String::from_utf8(out).expect("hex is valid utf-8")
}
fn hash_lp_blake3(hasher: &mut blake3::Hasher, bytes: &[u8]) -> Result<()> {
    let len = u32::try_from(bytes.len()).map_err(|_| SyncError::LogicalLimit)?;
    hasher.update(&len.to_be_bytes());
    hasher.update(bytes);
    Ok(())
}
fn tagged(tag: &str, bytes: &[u8]) -> Result<Digest> {
    let mut hasher = blake3::Hasher::new();
    hash_lp_blake3(&mut hasher, tag.as_bytes())?;
    hash_lp_blake3(&mut hasher, bytes)?;
    Ok(*hasher.finalize().as_bytes())
}
fn write_key<M: SyncModel>(out: &mut Vec<u8>, k: &ObjectKey<M>) -> Result<()> {
    out.extend_from_slice(b"{\"collection\":");
    write_json_str(out, M::collection_tag(&k.collection))?;
    out.extend_from_slice(b",\"id\":");
    write_uuid_json(out, k.id);
    out.push(b'}');
    Ok(())
}
fn write_dot(out: &mut Vec<u8>, d: Dot) {
    out.extend_from_slice(b"{\"counter\":");
    write_u64(out, d.counter);
    out.extend_from_slice(b",\"writer_incarnation\":");
    write_uuid_json(out, d.writer_incarnation);
    out.push(b'}');
}
fn write_revision(out: &mut Vec<u8>, r: Revision) {
    out.extend_from_slice(b"{\"actor\":");
    write_uuid_json(out, r.actor);
    out.extend_from_slice(b",\"counter\":");
    write_u64(out, r.counter);
    out.push(b'}');
}
fn valid_uuid(id: Uuid) -> bool {
    !id.is_nil()
}
fn valid_revision(r: Revision) -> bool {
    valid_uuid(r.actor) && r.counter > 0 && r.counter <= MAX_NUMBER
}
pub fn validate_candidate<M: SyncModel>(c: &Candidate<M>) -> Result<()> {
    validate_model::<M>()?;
    if c.namespace.is_nil()
        || c.key.id.is_nil()
        || c.dot.writer_incarnation.is_nil()
        || c.dot.counter == 0
        || c.dot.counter > MAX_NUMBER
        || !valid_revision(c.revision)
    {
        return Err(SyncError::Invalid("invalid candidate identity".into()));
    }
    if c.model.model != M::model_id() || c.model.schema != M::schema_id() {
        return Err(SyncError::IncompatibleModel);
    }
    if M::collection_from_tag(M::collection_tag(&c.key.collection))
        != Some(c.key.collection.clone())
        || !M::collections().contains(&c.key.collection)
    {
        return Err(SyncError::Invalid("unknown collection".into()));
    }
    let v = Some(c.payload.clone());
    M::validate(&c.key, &v)?;
    M::validate_revision(&c.key, &v, &c.revision)?;
    Ok(())
}
fn write_canonical_candidate_into<M: SyncModel>(c: &Candidate<M>, out: &mut Vec<u8>) -> Result<()> {
    validate_candidate(c)?;
    let start = out.len();
    out.extend_from_slice(b"{\"dot\":");
    write_dot(out, c.dot);
    out.extend_from_slice(b",\"key\":");
    write_key(out, &c.key)?;
    out.extend_from_slice(b",\"model\":{\"model\":");
    write_json_str(out, &c.model.model)?;
    out.extend_from_slice(b",\"schema\":");
    write_json_str(out, &c.model.schema)?;
    out.extend_from_slice(b"},\"namespace\":");
    write_uuid_json(out, c.namespace);
    out.extend_from_slice(b",\"payload\":");
    write_canonical_value(&c.payload, out)?;
    out.extend_from_slice(b",\"revision\":");
    write_revision(out, c.revision);
    out.push(b'}');
    if (out.len() - start) as u64 > MAX_CANDIDATE_BYTES {
        return Err(SyncError::LogicalLimit);
    }
    Ok(())
}
pub fn canonical_candidate<M: SyncModel>(c: &Candidate<M>) -> Result<Vec<u8>> {
    let mut out = Vec::with_capacity(256);
    write_canonical_candidate_into(c, &mut out)?;
    Ok(out)
}
/// Compute the candidate digest directly from verified canonical candidate bytes.
pub fn candidate_bytes_digest(canonical_bytes: &[u8]) -> Result<Digest> {
    tagged("sync.candidate", canonical_bytes)
}
pub fn candidate_digest<M: SyncModel>(c: &Candidate<M>) -> Result<Digest> {
    candidate_digest_bytes(&canonical_candidate(c)?)
}
pub fn candidate_digest_bytes(canonical: &[u8]) -> Result<Digest> {
    tagged("sync.candidate", canonical)
}
/// Deterministic displayed-value ordering. All surviving candidates remain stored.
pub fn candidate_rank<M: SyncModel>(c: &Candidate<M>) -> Result<(Revision, Digest, Dot)> {
    Ok((c.revision, candidate_digest(c)?, c.dot))
}
fn kind(k: ManifestKind) -> &'static str {
    match k {
        ManifestKind::KeyEvent => "key_event",
        ManifestKind::MergeEvent => "merge_event",
        ManifestKind::Context => "context",
        ManifestKind::ContextRoot => "context_root",
    }
}
fn manifest(m: &ManifestRef) -> Value {
    json!({"kind":kind(m.kind),"manifest_digest":hex(&m.manifest_digest),"content_digest":hex(&m.content_digest),"encoded_bytes":m.encoded_bytes,"item_count":m.item_count,"fragment_count":m.fragment_count})
}
fn range<M: SyncModel>(r: &KeyRange<M>) -> Result<Value> {
    if !M::collections().contains(&r.collection) {
        return Err(SyncError::Invalid("unknown collection".into()));
    }
    if r.lower.zip(r.upper).is_some_and(|(a, b)| a >= b) {
        return Err(SyncError::Invalid("invalid range".into()));
    }
    Ok(json!({"collection":M::collection_tag(&r.collection),"lower":r.lower,"upper":r.upper}))
}
fn write_canonical_context_into(context: &ExactContext, out: &mut Vec<u8>) -> Result<u64> {
    if context.writers.len() as u64 > MAX_LOGICAL_ITEMS {
        return Err(SyncError::LogicalLimit);
    }
    let start = out.len();
    out.extend_from_slice(b"{\"writers\":[");
    let mut last_writer = None;
    let mut count = 0u64;
    for (wi, w) in context.writers.iter().enumerate() {
        if w.writer_incarnation.is_nil()
            || w.prefix > MAX_NUMBER
            || last_writer.is_some_and(|last| last >= w.writer_incarnation)
            || (w.prefix == 0 && w.exceptions.is_empty())
        {
            return Err(SyncError::Invalid("noncanonical context writer".into()));
        }
        last_writer = Some(w.writer_incarnation);
        if wi > 0 {
            out.push(b',');
        }
        out.extend_from_slice(b"{\"exceptions\":[");
        let mut previous = w.prefix;
        for (ei, interval) in w.exceptions.iter().enumerate() {
            count = count.checked_add(1).ok_or(SyncError::LogicalLimit)?;
            if count > MAX_LOGICAL_ITEMS
                || interval.first <= previous + 1
                || interval.first > interval.last_inclusive
                || interval.last_inclusive > MAX_NUMBER
            {
                return Err(SyncError::Invalid("noncanonical context interval".into()));
            }
            previous = interval.last_inclusive;
            if ei > 0 {
                out.push(b',');
            }
            out.extend_from_slice(b"{\"first\":");
            write_u64(out, interval.first);
            out.extend_from_slice(b",\"last_inclusive\":");
            write_u64(out, interval.last_inclusive);
            out.push(b'}');
        }
        out.extend_from_slice(b"],\"prefix\":");
        write_u64(out, w.prefix);
        out.extend_from_slice(b",\"writer_incarnation\":");
        write_uuid_json(out, w.writer_incarnation);
        out.push(b'}');
    }
    out.extend_from_slice(b"]}");
    if (out.len() - start) as u64 > MAX_LOGICAL_BYTES {
        return Err(SyncError::LogicalLimit);
    }
    Ok(count)
}
pub fn canonical_event<M: SyncModel>(e: &Event<M>) -> Result<Vec<u8>> {
    let mut out = Vec::with_capacity(512);
    match e {
        Event::Key(k) => {
            if k.added.len() > 1 {
                return Err(SyncError::Invalid(
                    "key event has multiple additions".into(),
                ));
            }
            if k.removed
                .len()
                .checked_add(k.added.len())
                .is_none_or(|n| n as u64 > MAX_LOGICAL_ITEMS)
            {
                return Err(SyncError::LogicalLimit);
            }
            if !valid_revision(k.author) || k.key.id.is_nil() {
                return Err(SyncError::Invalid("invalid key event".into()));
            }
            if k.removed.iter().any(|dot| {
                dot.writer_incarnation.is_nil() || dot.counter == 0 || dot.counter > MAX_NUMBER
            }) {
                return Err(SyncError::Invalid("invalid removed dot".into()));
            }
            if k.removed.windows(2).any(|x| x[0] >= x[1])
                || k.added.windows(2).any(|x| x[0].dot >= x[1].dot)
            {
                return Err(SyncError::Invalid("unordered event".into()));
            }
            out.extend_from_slice(b"{\"added\":[");
            for (i, c) in k.added.iter().enumerate() {
                if c.key != k.key {
                    return Err(SyncError::Invalid("key mismatch".into()));
                }
                if c.revision != k.author {
                    return Err(SyncError::Invalid(
                        "candidate revision differs from operation".into(),
                    ));
                }
                if i > 0 {
                    out.push(b',');
                }
                write_canonical_candidate_into(c, &mut out)?;
            }
            out.extend_from_slice(b"],\"author\":");
            write_revision(&mut out, k.author);
            out.extend_from_slice(b",\"key\":");
            write_key(&mut out, &k.key)?;
            out.extend_from_slice(b",\"kind\":\"key\",\"removed\":[");
            for (i, dot) in k.removed.iter().enumerate() {
                if i > 0 {
                    out.push(b',');
                }
                write_dot(&mut out, *dot);
            }
            out.extend_from_slice(b"]}");
        }
        Event::Merge(m) => {
            validate_model::<M>()?;
            valid_tag(M::collection_tag(&m.collection))?;
            if !M::collections().contains(&m.collection) {
                return Err(SyncError::Invalid("unknown collection".into()));
            }
            let observed = causal_context(&m.observed)?;
            if m.added.is_empty() && observed.is_empty() {
                return Err(SyncError::Invalid("empty merge event".into()));
            }
            if m.added
                .len()
                .checked_add(observed.intervals().count())
                .is_none_or(|n| n as u64 > MAX_LOGICAL_ITEMS)
            {
                return Err(SyncError::LogicalLimit);
            }
            out.reserve(m.added.len().saturating_mul(256));
            out.extend_from_slice(b"{\"added\":[");
            let mut previous = None;
            let mut dots = BTreeSet::new();
            for (i, c) in m.added.iter().enumerate() {
                let cursor = CandidateCursor {
                    key: c.key.clone(),
                    dot: c.dot,
                };
                if c.key.collection != m.collection
                    || previous.as_ref().is_some_and(|p| p >= &cursor)
                    || !dots.insert(c.dot)
                    || observed.contains(crate::causal::Dot {
                        writer: c.dot.writer_incarnation,
                        counter: c.dot.counter,
                    })
                {
                    return Err(SyncError::Invalid("invalid merge additions".into()));
                }
                if i > 0 {
                    out.push(b',');
                }
                write_canonical_candidate_into(c, &mut out)?;
                previous = Some(cursor);
            }
            out.extend_from_slice(b"],\"collection\":");
            write_json_str(&mut out, M::collection_tag(&m.collection))?;
            out.extend_from_slice(b",\"kind\":\"merge\",\"observed\":");
            write_canonical_context_into(&m.observed, &mut out)?;
            out.push(b'}');
        }
    }
    if out.len() as u64 > MAX_LOGICAL_BYTES {
        return Err(SyncError::LogicalLimit);
    }
    Ok(out)
}
/// Compute the event digest directly from verified canonical event bytes.
pub fn event_bytes_digest(canonical_bytes: &[u8]) -> Result<Digest> {
    tagged("sync.event", canonical_bytes)
}
pub fn event_digest<M: SyncModel>(e: &Event<M>) -> Result<Digest> {
    event_digest_bytes(&canonical_event(e)?)
}
pub fn event_digest_bytes(canonical: &[u8]) -> Result<Digest> {
    tagged("sync.event", canonical)
}
pub fn scope_id<M: SyncModel>(scope: &Scope<M>) -> Result<Digest> {
    validate_model::<M>()?;
    if scope.collections.is_empty() || scope.collections.len() > MAX_COLLECTIONS {
        return Err(SyncError::Invalid("invalid scope".into()));
    }
    let all = M::collections();
    let mut tags: Vec<_> = scope.collections.iter().map(M::collection_tag).collect();
    if scope
        .collections
        .iter()
        .any(|collection| !all.contains(collection))
    {
        return Err(SyncError::Invalid("unknown scoped collection".into()));
    }
    tags.sort_unstable();
    let mut hasher = blake3::Hasher::new();
    hash_lp_blake3(&mut hasher, b"sync.scope")?;
    hash_lp_blake3(&mut hasher, M::model_id().as_bytes())?;
    hash_lp_blake3(&mut hasher, M::schema_id().as_bytes())?;
    hasher.update(&(tags.len() as u64).to_be_bytes());
    for t in tags {
        hash_lp_blake3(&mut hasher, t.as_bytes())?;
    }
    Ok(*hasher.finalize().as_bytes())
}
pub fn initial_anchor(i: &StoreIdentity) -> Result<Digest> {
    if i.namespace.is_nil() || i.replica.is_nil() || i.generation.is_nil() {
        return Err(SyncError::Invalid("invalid source identity".into()));
    }
    valid_tag(&i.model.model)?;
    valid_tag(&i.model.schema)?;
    let mut hasher = blake3::Hasher::new();
    hash_lp_blake3(&mut hasher, b"sync.history.initial")?;
    hasher.update(i.namespace.as_bytes());
    hasher.update(i.replica.as_bytes());
    hasher.update(i.generation.as_bytes());
    hash_lp_blake3(&mut hasher, i.model.model.as_bytes())?;
    hash_lp_blake3(&mut hasher, i.model.schema.as_bytes())?;
    Ok(*hasher.finalize().as_bytes())
}
pub fn next_anchor<M: SyncModel>(
    previous: Digest,
    sequence: u64,
    collection: &M::Collection,
    digest: Digest,
) -> Result<Digest> {
    if sequence == 0 || sequence > MAX_NUMBER {
        return Err(SyncError::Invalid("invalid sequence".into()));
    }
    let mut hasher = blake3::Hasher::new();
    hash_lp_blake3(&mut hasher, b"sync.history.link")?;
    hasher.update(&previous);
    hasher.update(&sequence.to_be_bytes());
    hash_lp_blake3(&mut hasher, M::collection_tag(collection).as_bytes())?;
    hasher.update(&digest);
    Ok(*hasher.finalize().as_bytes())
}
fn fields<'a>(v: &'a Value, names: &[&str]) -> Result<&'a serde_json::Map<String, Value>> {
    let m = v
        .as_object()
        .ok_or(SyncError::Invalid("expected object".into()))?;
    if m.len() != names.len() || names.iter().any(|n| !m.contains_key(*n)) {
        return Err(SyncError::Invalid("unknown or missing field".into()));
    }
    Ok(m)
}
fn parse_uuid(v: &Value) -> Result<Uuid> {
    let s = v
        .as_str()
        .ok_or(SyncError::Invalid("invalid UUID".into()))?;
    let id = Uuid::parse_str(s).map_err(|_| SyncError::Invalid("invalid UUID".into()))?;
    if id.to_string() != s {
        return Err(SyncError::Invalid("noncanonical UUID".into()));
    }
    Ok(id)
}
fn number(v: &Value) -> Result<u64> {
    v.as_u64()
        .filter(|n| *n <= MAX_NUMBER)
        .ok_or(SyncError::Invalid("invalid number".into()))
}
#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct RawModelId {
    model: String,
    schema: String,
}
#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct RawObjectKey {
    collection: String,
    id: String,
}
#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct RawDot {
    writer_incarnation: String,
    counter: u64,
}
#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct RawRevision {
    counter: u64,
    actor: String,
}
#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct RawCandidate<P> {
    model: RawModelId,
    namespace: String,
    key: RawObjectKey,
    dot: RawDot,
    revision: RawRevision,
    payload: P,
}
#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct RawCounterInterval {
    first: u64,
    last_inclusive: u64,
}
#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct RawWriterContext {
    writer_incarnation: String,
    prefix: u64,
    exceptions: Vec<RawCounterInterval>,
}
#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct RawExactContext {
    writers: Vec<RawWriterContext>,
}
#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct RawEventEnvelope<P> {
    kind: String,
    added: Vec<RawCandidate<P>>,
    key: Option<RawObjectKey>,
    author: Option<RawRevision>,
    removed: Option<Vec<RawDot>>,
    collection: Option<String>,
    observed: Option<RawExactContext>,
}

fn parse_uuid_str(s: &str) -> Result<Uuid> {
    let id = Uuid::parse_str(s).map_err(|_| SyncError::Invalid("invalid UUID".into()))?;
    let mut buf = [0u8; 36];
    if id.hyphenated().encode_lower(&mut buf) != s {
        return Err(SyncError::Invalid("noncanonical UUID".into()));
    }
    Ok(id)
}
fn check_number(n: u64) -> Result<u64> {
    if n <= MAX_NUMBER {
        Ok(n)
    } else {
        Err(SyncError::Invalid("invalid number".into()))
    }
}
fn convert_raw_key<M: SyncModel>(raw: RawObjectKey) -> Result<ObjectKey<M>> {
    let collection = M::collection_from_tag(&raw.collection)
        .ok_or(SyncError::Invalid("unknown collection".into()))?;
    if M::collection_tag(&collection) != raw.collection {
        return Err(SyncError::Invalid("unstable collection".into()));
    }
    Ok(ObjectKey {
        collection,
        id: parse_uuid_str(&raw.id)?,
    })
}
fn convert_raw_dot(raw: RawDot) -> Result<Dot> {
    Ok(Dot {
        writer_incarnation: parse_uuid_str(&raw.writer_incarnation)?,
        counter: check_number(raw.counter)?,
    })
}
fn convert_raw_revision(raw: RawRevision) -> Result<Revision> {
    Ok(Revision {
        counter: check_number(raw.counter)?,
        actor: parse_uuid_str(&raw.actor)?,
    })
}
fn convert_raw_candidate<M: SyncModel>(raw: RawCandidate<M::Payload>) -> Result<Candidate<M>> {
    let candidate = Candidate {
        model: ModelId {
            model: raw.model.model,
            schema: raw.model.schema,
        },
        namespace: parse_uuid_str(&raw.namespace)?,
        key: convert_raw_key(raw.key)?,
        dot: convert_raw_dot(raw.dot)?,
        revision: convert_raw_revision(raw.revision)?,
        payload: raw.payload,
    };
    validate_candidate(&candidate)?;
    Ok(candidate)
}
fn convert_raw_context(raw: RawExactContext) -> Result<ExactContext> {
    let mut writers = Vec::with_capacity(raw.writers.len());
    for w in raw.writers {
        let mut exceptions = Vec::with_capacity(w.exceptions.len());
        for interval in w.exceptions {
            exceptions.push(CounterInterval {
                first: check_number(interval.first)?,
                last_inclusive: check_number(interval.last_inclusive)?,
            });
        }
        writers.push(WriterContext {
            writer_incarnation: parse_uuid_str(&w.writer_incarnation)?,
            prefix: check_number(w.prefix)?,
            exceptions,
        });
    }
    Ok(ExactContext { writers })
}

/// Decode only the one canonical form; rejects alternate encoding, duplicate and unknown fields.
pub fn decode_candidate<M: SyncModel>(bytes: &[u8]) -> Result<Candidate<M>> {
    if bytes.len() as u64 > MAX_CANDIDATE_BYTES {
        return Err(SyncError::LogicalLimit);
    }
    let raw: RawCandidate<M::Payload> = serde_json::from_slice(bytes).map_err(err)?;
    let candidate = convert_raw_candidate(raw)?;
    if canonical_candidate(&candidate)? != bytes {
        return Err(SyncError::Invalid("noncanonical candidate encoding".into()));
    }
    Ok(candidate)
}
fn parse_digest(v: &Value) -> Result<Digest> {
    let s = v
        .as_str()
        .ok_or(SyncError::Invalid("invalid digest".into()))?;
    if s.len() != 64
        || !s
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
    {
        return Err(SyncError::Invalid("noncanonical digest".into()));
    }
    let mut d = [0u8; 32];
    for (i, x) in d.iter_mut().enumerate() {
        *x = u8::from_str_radix(&s[i * 2..i * 2 + 2], 16)
            .map_err(|_| SyncError::Invalid("invalid digest".into()))?;
    }
    Ok(d)
}
fn decode_manifest(v: &Value) -> Result<ManifestRef> {
    let m = fields(
        v,
        &[
            "kind",
            "manifest_digest",
            "content_digest",
            "encoded_bytes",
            "item_count",
            "fragment_count",
        ],
    )?;
    let kind = match m["kind"].as_str() {
        Some("key_event") => ManifestKind::KeyEvent,
        Some("merge_event") => ManifestKind::MergeEvent,
        Some("context") => ManifestKind::Context,
        Some("context_root") => ManifestKind::ContextRoot,
        _ => return Err(SyncError::Invalid("invalid manifest kind".into())),
    };
    Ok(ManifestRef {
        kind,
        manifest_digest: parse_digest(&m["manifest_digest"])?,
        content_digest: parse_digest(&m["content_digest"])?,
        encoded_bytes: number(&m["encoded_bytes"])?,
        item_count: number(&m["item_count"])?,
        fragment_count: u32::try_from(number(&m["fragment_count"])?).map_err(err)?,
    })
}
fn decode_range<M: SyncModel>(v: &Value) -> Result<KeyRange<M>> {
    let m = fields(v, &["collection", "lower", "upper"])?;
    let tag = m["collection"]
        .as_str()
        .ok_or(SyncError::Invalid("invalid collection".into()))?;
    let collection =
        M::collection_from_tag(tag).ok_or(SyncError::Invalid("unknown collection".into()))?;
    let lower = if m["lower"].is_null() {
        None
    } else {
        Some(parse_uuid(&m["lower"])?)
    };
    let upper = if m["upper"].is_null() {
        None
    } else {
        Some(parse_uuid(&m["upper"])?)
    };
    let value = KeyRange {
        collection,
        lower,
        upper,
    };
    range(&value)?;
    Ok(value)
}
/// Decode an exact canonical logical event; unknown, duplicate or noncanonical fields fail.
pub fn decode_event<M: SyncModel>(bytes: &[u8]) -> Result<Event<M>> {
    if bytes.len() as u64 > MAX_LOGICAL_BYTES {
        return Err(SyncError::LogicalLimit);
    }
    let raw: RawEventEnvelope<M::Payload> = serde_json::from_slice(bytes).map_err(err)?;
    let event = match raw.kind.as_str() {
        "key" => {
            if raw.collection.is_some() || raw.observed.is_some() {
                return Err(SyncError::Invalid("unexpected field in key event".into()));
            }
            let (Some(key), Some(author), Some(removed)) = (raw.key, raw.author, raw.removed)
            else {
                return Err(SyncError::Invalid("missing field in key event".into()));
            };
            Event::Key(KeyDelta {
                key: convert_raw_key(key)?,
                author: convert_raw_revision(author)?,
                removed: removed
                    .into_iter()
                    .map(convert_raw_dot)
                    .collect::<Result<Vec<_>>>()?,
                added: raw
                    .added
                    .into_iter()
                    .map(convert_raw_candidate)
                    .collect::<Result<Vec<_>>>()?,
            })
        }
        "merge" => {
            if raw.key.is_some() || raw.author.is_some() || raw.removed.is_some() {
                return Err(SyncError::Invalid("unexpected field in merge event".into()));
            }
            let (Some(collection), Some(observed)) = (raw.collection, raw.observed) else {
                return Err(SyncError::Invalid("missing field in merge event".into()));
            };
            let collection = M::collection_from_tag(&collection)
                .filter(|c| M::collection_tag(c) == collection)
                .ok_or(SyncError::Invalid("unknown collection".into()))?;
            let added = raw
                .added
                .into_iter()
                .map(convert_raw_candidate)
                .collect::<Result<Vec<_>>>()?;
            let observed = convert_raw_context(observed)?;
            Event::Merge(Box::new(MergeDelta {
                collection,
                added,
                observed,
            }))
        }
        _ => return Err(SyncError::Invalid("invalid event kind".into())),
    };
    if canonical_event(&event)? != bytes {
        return Err(SyncError::Invalid("noncanonical event encoding".into()));
    }
    Ok(event)
}
/// Canonical exact context; writer and exception order must already be canonical.
pub fn canonical_context(context: &ExactContext) -> Result<Vec<u8>> {
    let mut out = Vec::with_capacity(64 + context.writers.len() * 96);
    write_canonical_context_into(context, &mut out)?;
    Ok(out)
}
pub fn context_digest(context: &ExactContext) -> Result<Digest> {
    tagged("sync.context", &canonical_context(context)?)
}
pub fn decode_context(bytes: &[u8]) -> Result<ExactContext> {
    if bytes.len() as u64 > MAX_LOGICAL_BYTES {
        return Err(SyncError::LogicalLimit);
    }
    let raw: RawExactContext = serde_json::from_slice(bytes).map_err(err)?;
    let context = convert_raw_context(raw)?;
    if canonical_context(&context)? != bytes {
        return Err(SyncError::Invalid("noncanonical context encoding".into()));
    }
    Ok(context)
}
/// Convert verified protocol context to the exact causal primitive.
pub fn causal_context(context: &ExactContext) -> Result<crate::causal::Context> {
    if context.writers.len() as u64 > MAX_LOGICAL_ITEMS {
        return Err(SyncError::LogicalLimit);
    }
    let mut last_writer = None;
    let mut count = 0u64;
    let mut out = Context::default();
    for writer in &context.writers {
        if writer.writer_incarnation.is_nil()
            || writer.prefix > MAX_NUMBER
            || last_writer.is_some_and(|last| last >= writer.writer_incarnation)
            || (writer.prefix == 0 && writer.exceptions.is_empty())
        {
            return Err(SyncError::Invalid("noncanonical context writer".into()));
        }
        last_writer = Some(writer.writer_incarnation);
        if writer.prefix > 0 {
            out.insert_interval(writer.writer_incarnation, 1, writer.prefix)
                .map_err(err)?;
        }
        let mut previous = writer.prefix;
        for interval in &writer.exceptions {
            count = count.checked_add(1).ok_or(SyncError::LogicalLimit)?;
            if count > MAX_LOGICAL_ITEMS
                || interval.first <= previous + 1
                || interval.first > interval.last_inclusive
                || interval.last_inclusive > MAX_NUMBER
            {
                return Err(SyncError::Invalid("noncanonical context interval".into()));
            }
            previous = interval.last_inclusive;
            out.insert_interval(
                writer.writer_incarnation,
                interval.first,
                interval.last_inclusive,
            )
            .map_err(err)?;
        }
    }
    Ok(out)
}
/// Convert the causal primitive to its canonical protocol representation.
pub fn exact_context(context: &crate::causal::Context) -> ExactContext {
    ExactContext {
        writers: context
            .entries()
            .map(|(writer, prefix, intervals)| WriterContext {
                writer_incarnation: writer,
                prefix,
                exceptions: intervals
                    .iter()
                    .map(|&(first, last_inclusive)| CounterInterval {
                        first,
                        last_inclusive,
                    })
                    .collect(),
            })
            .collect(),
    }
}

/// Encode the exact scoped collection contexts.
pub fn canonical_context_root<M: SyncModel>(root: &ContextRoot<M>) -> Result<Vec<u8>> {
    let digest = scope_id(&root.scope)?;
    if root.contexts.len() != root.scope.collections.len() {
        return Err(SyncError::Invalid("context root coverage mismatch".into()));
    }
    let mut previous: Option<&str> = None;
    let mut refs = Vec::with_capacity(root.contexts.len());
    for item in &root.contexts {
        let tag = M::collection_tag(&item.collection);
        if !root.scope.collections.contains(&item.collection) || previous.is_some_and(|p| p >= tag)
        {
            return Err(SyncError::Invalid(
                "invalid context root ordering or collection".into(),
            ));
        }
        previous = Some(tag);
        let m = &item.context.manifest;
        if m.kind != ManifestKind::Context
            || m.encoded_bytes == 0
            || m.encoded_bytes > MAX_LOGICAL_BYTES
            || m.item_count > MAX_LOGICAL_ITEMS
            || m.fragment_count == 0
            || m.fragment_count > MAX_FRAGMENTS
            || manifest_digest(m)? != m.manifest_digest
        {
            return Err(SyncError::Invalid("invalid context manifest".into()));
        }
        refs.push(json!({"collection":tag,"context":{"digest":hex(&item.context.digest),"manifest":manifest(m)}}));
    }
    let bytes = encode(&json!({"scope":hex(&digest),"contexts":refs}))?;
    if bytes.len() as u64 > MAX_LOGICAL_BYTES {
        return Err(SyncError::LogicalLimit);
    }
    Ok(bytes)
}
/// Decode only against the caller's expected scope; verify exact canonical bytes.
pub fn decode_context_root<M: SyncModel>(scope: &Scope<M>, bytes: &[u8]) -> Result<ContextRoot<M>> {
    if bytes.len() as u64 > MAX_LOGICAL_BYTES {
        return Err(SyncError::LogicalLimit);
    }
    let v: Value = serde_json::from_slice(bytes).map_err(err)?;
    let fields = fields(&v, &["scope", "contexts"])?;
    if parse_digest(&fields["scope"])? != scope_id(scope)? {
        return Err(SyncError::Invalid("context root scope mismatch".into()));
    }
    let mut contexts = Vec::new();
    for entry in fields["contexts"]
        .as_array()
        .ok_or(SyncError::Invalid("invalid context root contexts".into()))?
    {
        let entry = self::fields(entry, &["collection", "context"])?;
        let tag = entry["collection"]
            .as_str()
            .ok_or(SyncError::Invalid("invalid collection tag".into()))?;
        let collection = M::collection_from_tag(tag)
            .ok_or(SyncError::Invalid("unknown collection tag".into()))?;
        let context = self::fields(&entry["context"], &["digest", "manifest"])?;
        contexts.push(CollectionContext {
            collection,
            context: ContextRef {
                digest: parse_digest(&context["digest"])?,
                manifest: decode_manifest(&context["manifest"])?,
            },
        });
    }
    let root = ContextRoot {
        scope: scope.clone(),
        contexts,
    };
    if canonical_context_root(&root)? != bytes {
        return Err(SyncError::Invalid(
            "noncanonical context root encoding".into(),
        ));
    }
    Ok(root)
}

/// Incremental candidate-only range hash, fed in cursor order.
#[derive(Clone)]
pub struct RangeHasher<M: SyncModel> {
    hash: PortableHasher,
    scope_digest: Digest,
    parent: KeyRange<M>,
    candidates_expected: u64,
    candidate_bytes_expected: u64,
    candidates_seen: u64,
    candidate_bytes_seen: u64,
    last_candidate: Option<CandidateCursor<M>>,
}
fn hash_lp(hasher: &mut PortableHasher, bytes: &[u8]) -> Result<()> {
    let n = u32::try_from(bytes.len()).map_err(|_| SyncError::LogicalLimit)?;
    hasher.update(&n.to_be_bytes())?;
    hasher.update(bytes)?;
    Ok(())
}
impl<M: SyncModel> RangeHasher<M> {
    pub fn new(
        scope: &Scope<M>,
        parent: KeyRange<M>,
        candidate_count: u64,
        candidate_bytes: u64,
    ) -> Result<Self> {
        if !scope.collections.contains(&parent.collection)
            || candidate_count > MAX_NUMBER
            || candidate_bytes > MAX_NUMBER
        {
            return Err(SyncError::LogicalLimit);
        }
        let bounds = encode(&range(&parent)?)?;
        let mut hash = PortableHasher::new();
        hash_lp(&mut hash, b"sync.range")?;
        hash_lp(&mut hash, M::model_id().as_bytes())?;
        hash_lp(&mut hash, M::schema_id().as_bytes())?;
        let scope_digest = scope_id(scope)?;
        hash.update(&scope_digest)?;
        hash_lp(&mut hash, &bounds)?;
        hash.update(&candidate_count.to_be_bytes())?;
        hash.update(&candidate_bytes.to_be_bytes())?;
        Ok(Self {
            hash,
            scope_digest,
            parent,
            candidates_expected: candidate_count,
            candidate_bytes_expected: candidate_bytes,
            candidates_seen: 0,
            candidate_bytes_seen: 0,
            last_candidate: None,
        })
    }
    /// Push the stored content digest of a candidate without decoding its body.
    /// The digest column commits to exactly the tagged canonical bytes that
    /// `push_candidate` hashes; receivers re-derive the aggregate from the
    /// transferred bodies before admitting a range.
    pub fn push_candidate_digest(
        &mut self,
        cursor: CandidateCursor<M>,
        digest: &[u8],
        body_len: u64,
    ) -> Result<()> {
        if self.candidates_seen >= self.candidates_expected
            || cursor.key.collection != self.parent.collection
            || self.parent.lower.is_some_and(|x| cursor.key.id < x)
            || self.parent.upper.is_some_and(|x| cursor.key.id >= x)
            || body_len == 0
            || body_len > MAX_CANDIDATE_BYTES
            || digest.len() != 32
        {
            return Err(SyncError::Invalid(
                "candidate outside range or sequence".into(),
            ));
        }
        if self
            .last_candidate
            .as_ref()
            .is_some_and(|last| last >= &cursor)
        {
            return Err(SyncError::Invalid("candidate order".into()));
        }
        let candidate_bytes_seen = self
            .candidate_bytes_seen
            .checked_add(body_len)
            .ok_or(SyncError::LogicalLimit)?;
        if candidate_bytes_seen > self.candidate_bytes_expected {
            return Err(SyncError::Invalid("candidate byte count".into()));
        }
        let mut hash = self.hash.clone();
        hash.update(digest)?;
        self.hash = hash;
        self.candidate_bytes_seen = candidate_bytes_seen;
        self.candidates_seen += 1;
        self.last_candidate = Some(cursor);
        Ok(())
    }
    /// Feed a candidate whose canonical bytes and digest have already been verified.
    pub fn push_verified_candidate(
        &mut self,
        cursor: CandidateCursor<M>,
        encoded_bytes: u64,
        digest: Digest,
    ) -> Result<()> {
        self.push_candidate_digest(cursor, &digest, encoded_bytes)
    }
    pub fn push_candidate(&mut self, candidate: &Candidate<M>) -> Result<()> {
        let encoded = canonical_candidate(candidate)?;
        let digest = tagged("sync.candidate", &encoded)?;
        self.push_candidate_digest(
            CandidateCursor {
                key: candidate.key.clone(),
                dot: candidate.dot,
            },
            &digest,
            encoded.len() as u64,
        )
    }
    /// Versioned portable state for durable bounded source work.
    pub fn checkpoint(&self) -> Result<Vec<u8>> {
        let hash: String = self
            .hash
            .checkpoint()
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect();
        encode(
            &json!({"version":2,"model":M::model_id(),"schema":M::schema_id(),"scope":hex(&self.scope_digest),"parent":range(&self.parent)?,"candidates_expected":self.candidates_expected,"candidate_bytes_expected":self.candidate_bytes_expected,"candidates_seen":self.candidates_seen,"candidate_bytes_seen":self.candidate_bytes_seen,"last_candidate":self.last_candidate,"hash":hash}),
        )
    }
    /// Restore only for the caller's pinned scope/range; invalid state is rejected.
    pub fn from_checkpoint(scope: &Scope<M>, parent: &KeyRange<M>, bytes: &[u8]) -> Result<Self> {
        if bytes.len() > 64 * 1024 {
            return Err(SyncError::LogicalLimit);
        }
        let value: Value = serde_json::from_slice(bytes).map_err(err)?;
        let m = fields(
            &value,
            &[
                "version",
                "model",
                "schema",
                "scope",
                "parent",
                "candidates_expected",
                "candidate_bytes_expected",
                "candidates_seen",
                "candidate_bytes_seen",
                "last_candidate",
                "hash",
            ],
        )?;
        if number(&m["version"])? != 2
            || m["model"].as_str() != Some(M::model_id())
            || m["schema"].as_str() != Some(M::schema_id())
            || parse_digest(&m["scope"])? != scope_id(scope)?
            || decode_range::<M>(&m["parent"])? != *parent
            || !scope.collections.contains(&parent.collection)
            || encode(&value)? != bytes
        {
            return Err(SyncError::Invalid(
                "invalid range checkpoint identity".into(),
            ));
        }
        let last_candidate: Option<CandidateCursor<M>> =
            serde_json::from_value(m["last_candidate"].clone()).map_err(err)?;
        let candidates_expected = number(&m["candidates_expected"])?;
        let candidate_bytes_expected = number(&m["candidate_bytes_expected"])?;
        let candidates_seen = number(&m["candidates_seen"])?;
        let candidate_bytes_seen = number(&m["candidate_bytes_seen"])?;
        if candidates_seen > candidates_expected
            || candidate_bytes_seen > candidate_bytes_expected
            || (candidates_seen == 0 && (last_candidate.is_some() || candidate_bytes_seen != 0))
            || (candidates_seen > 0 && last_candidate.is_none())
        {
            return Err(SyncError::Invalid(
                "invalid range checkpoint progress".into(),
            ));
        }
        if let Some(cursor) = &last_candidate
            && (cursor.key.collection != parent.collection
                || parent.lower.is_some_and(|v| cursor.key.id < v)
                || parent.upper.is_some_and(|v| cursor.key.id >= v)
                || cursor.key.id.is_nil()
                || cursor.dot.writer_incarnation.is_nil()
                || cursor.dot.counter == 0
                || cursor.dot.counter > MAX_NUMBER)
        {
            return Err(SyncError::Invalid("invalid range checkpoint cursor".into()));
        }
        fn read_hash(value: &Value) -> Result<PortableHasher> {
            let text = value
                .as_str()
                .ok_or(SyncError::Invalid("invalid hash checkpoint".into()))?;
            if text.len() % 2 != 0
                || !text
                    .bytes()
                    .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
            {
                return Err(SyncError::Invalid(
                    "invalid hash checkpoint encoding".into(),
                ));
            }
            let bytes = (0..text.len())
                .step_by(2)
                .map(|i| u8::from_str_radix(&text[i..i + 2], 16).map_err(err))
                .collect::<Result<Vec<_>>>()?;
            PortableHasher::from_checkpoint(&bytes)
        }
        let hash = read_hash(&m["hash"])?;
        let base = Self::new(
            scope,
            parent.clone(),
            candidates_expected,
            candidate_bytes_expected,
        )?;
        let main_delta = hash
            .len()
            .checked_sub(base.hash.len())
            .ok_or(SyncError::Invalid("range checkpoint hash length".into()))?;
        if main_delta
            != candidates_seen
                .checked_mul(32)
                .ok_or(SyncError::LogicalLimit)?
        {
            return Err(SyncError::Invalid("range checkpoint hash progress".into()));
        }
        Ok(Self {
            hash,
            scope_digest: scope_id(scope)?,
            parent: parent.clone(),
            candidates_expected,
            candidate_bytes_expected,
            candidates_seen,
            candidate_bytes_seen,
            last_candidate,
        })
    }
    pub fn finish(self) -> Result<Digest> {
        if self.candidates_seen != self.candidates_expected
            || self.candidate_bytes_seen != self.candidate_bytes_expected
        {
            return Err(SyncError::IncompleteCoverage);
        }
        Ok(self.hash.finish())
    }
}

/// Decode peer bytes, classifying serialization failures as invalid peer input.
pub fn decode_candidate_remote<M: SyncModel>(bytes: &[u8]) -> Result<Candidate<M>> {
    decode_candidate(bytes).map_err(remote_decode_error)
}
pub fn decode_event_remote<M: SyncModel>(bytes: &[u8]) -> Result<Event<M>> {
    decode_event(bytes).map_err(remote_decode_error)
}
pub fn decode_context_remote(bytes: &[u8]) -> Result<ExactContext> {
    decode_context(bytes).map_err(remote_decode_error)
}
pub fn decode_context_root_remote<M: SyncModel>(
    scope: &Scope<M>,
    bytes: &[u8],
) -> Result<ContextRoot<M>> {
    decode_context_root(scope, bytes).map_err(remote_decode_error)
}
fn remote_decode_error(error: SyncError) -> SyncError {
    match error {
        SyncError::Storage(message) => SyncError::Invalid(message),
        other => other,
    }
}

#[cfg(test)]
mod codec_compat_tests {
    use super::*;
    use std::cmp::Ordering;

    #[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
    struct TestCollection;

    #[derive(Clone, Copy, Debug)]
    struct F32Key(f32);
    impl PartialEq for F32Key {
        fn eq(&self, other: &Self) -> bool {
            self.0.to_bits() == other.0.to_bits()
        }
    }
    impl Eq for F32Key {}
    impl PartialOrd for F32Key {
        fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
            Some(self.cmp(other))
        }
    }
    impl Ord for F32Key {
        fn cmp(&self, other: &Self) -> Ordering {
            self.0.total_cmp(&other.0)
        }
    }
    impl Serialize for F32Key {
        fn serialize<S: Serializer>(&self, serializer: S) -> StdResult<S::Ok, S::Error> {
            serializer.serialize_f32(self.0)
        }
    }
    impl<'de> serde::Deserialize<'de> for F32Key {
        fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> StdResult<Self, D::Error> {
            f32::deserialize(deserializer).map(Self)
        }
    }

    #[derive(Clone, Debug, PartialEq, Eq, Serialize, serde::Deserialize)]
    struct F32MapPayload {
        scores: BTreeMap<F32Key, String>,
    }
    #[derive(Clone, Debug, PartialEq, Eq)]
    struct F32MapModel;
    impl SyncModel for F32MapModel {
        type Collection = TestCollection;
        type Payload = F32MapPayload;
        fn model_id() -> &'static str {
            "test.f32_map"
        }
        fn schema_id() -> &'static str {
            "v1"
        }
        fn collections() -> Vec<Self::Collection> {
            vec![TestCollection]
        }
        fn collection_tag(_: &Self::Collection) -> &'static str {
            "items"
        }
        fn collection_from_tag(tag: &str) -> Option<Self::Collection> {
            (tag == "items").then_some(TestCollection)
        }
        fn validate(_key: &ObjectKey<Self>, _value: &Option<Self::Payload>) -> Result<()> {
            Ok(())
        }
    }

    #[derive(Clone, Debug, PartialEq, Eq, Serialize, serde::Deserialize)]
    struct IntMapPayload {
        labels: BTreeMap<u32, String>,
    }
    #[derive(Clone, Debug, PartialEq, Eq)]
    struct IntMapModel;
    impl SyncModel for IntMapModel {
        type Collection = TestCollection;
        type Payload = IntMapPayload;
        fn model_id() -> &'static str {
            "test.int_map"
        }
        fn schema_id() -> &'static str {
            "v1"
        }
        fn collections() -> Vec<Self::Collection> {
            vec![TestCollection]
        }
        fn collection_tag(_: &Self::Collection) -> &'static str {
            "items"
        }
        fn collection_from_tag(tag: &str) -> Option<Self::Collection> {
            (tag == "items").then_some(TestCollection)
        }
        fn validate(_key: &ObjectKey<Self>, _value: &Option<Self::Payload>) -> Result<()> {
            Ok(())
        }
    }

    fn legacy_sorted_json(v: &Value, out: &mut Vec<u8>) {
        match v {
            Value::Object(m) => {
                out.push(b'{');
                let mut keys: Vec<_> = m.keys().collect();
                keys.sort_unstable();
                for (i, k) in keys.iter().enumerate() {
                    if i > 0 {
                        out.push(b',');
                    }
                    serde_json::to_writer(&mut *out, k).unwrap();
                    out.push(b':');
                    legacy_sorted_json(&m[*k], out);
                }
                out.push(b'}');
            }
            Value::Array(a) => {
                out.push(b'[');
                for (i, item) in a.iter().enumerate() {
                    if i > 0 {
                        out.push(b',');
                    }
                    legacy_sorted_json(item, out);
                }
                out.push(b']');
            }
            _ => serde_json::to_writer(out, v).unwrap(),
        }
    }

    #[test]
    fn canonical_f32_matches_serde_json_value_f64_widening() {
        #[derive(Serialize)]
        struct Payload {
            score: f32,
        }
        let sample = Payload { score: 0.1_f32 };
        let mut out = Vec::new();
        write_canonical_value(&sample, &mut out).unwrap();
        let expected = serde_json::to_vec(&serde_json::to_value(&sample).unwrap()).unwrap();
        assert_eq!(out, expected);
        assert_eq!(out, br#"{"score":0.10000000149011612}"#);
    }

    #[test]
    fn canonical_f32_map_key_preserves_unwidened_key_and_decodes_previous_bytes() {
        let mut scores = BTreeMap::new();
        scores.insert(F32Key(0.1_f32), "a".to_owned());
        let payload = F32MapPayload { scores };

        let mut out = Vec::new();
        write_canonical_value(&payload, &mut out).unwrap();
        assert_eq!(out, br#"{"scores":{"0.1":"a"}}"#);

        let candidate = Candidate::<F32MapModel> {
            model: ModelId {
                model: F32MapModel::model_id().to_owned(),
                schema: F32MapModel::schema_id().to_owned(),
            },
            namespace: Uuid::from_u128(1),
            key: ObjectKey {
                collection: TestCollection,
                id: Uuid::from_u128(2),
            },
            dot: Dot {
                writer_incarnation: Uuid::from_u128(3),
                counter: 1,
            },
            revision: Revision {
                counter: 1,
                actor: Uuid::from_u128(4),
            },
            payload,
        };
        let legacy_value = serde_json::json!({
            "model": {"model": F32MapModel::model_id(), "schema": F32MapModel::schema_id()},
            "namespace": candidate.namespace,
            "key": {"collection": "items", "id": candidate.key.id},
            "dot": {"writer_incarnation": candidate.dot.writer_incarnation, "counter": candidate.dot.counter},
            "revision": {"counter": candidate.revision.counter, "actor": candidate.revision.actor},
            "payload": serde_json::to_value(&candidate.payload).unwrap(),
        });
        let mut legacy_bytes = Vec::new();
        legacy_sorted_json(&legacy_value, &mut legacy_bytes);

        let current_bytes = canonical_candidate(&candidate).unwrap();
        assert_eq!(current_bytes, legacy_bytes);
        let decoded = decode_candidate::<F32MapModel>(&legacy_bytes).unwrap();
        assert_eq!(decoded, candidate);
    }

    #[test]
    fn integer_keyed_map_payload_round_trips_candidate_and_events() {
        let mut labels = BTreeMap::new();
        labels.insert(7u32, "seven".to_owned());
        labels.insert(42u32, "answer".to_owned());
        let candidate = Candidate::<IntMapModel> {
            model: ModelId {
                model: IntMapModel::model_id().to_owned(),
                schema: IntMapModel::schema_id().to_owned(),
            },
            namespace: Uuid::from_u128(10),
            key: ObjectKey {
                collection: TestCollection,
                id: Uuid::from_u128(20),
            },
            dot: Dot {
                writer_incarnation: Uuid::from_u128(30),
                counter: 1,
            },
            revision: Revision {
                counter: 1,
                actor: Uuid::from_u128(40),
            },
            payload: IntMapPayload { labels },
        };

        let cand_bytes = canonical_candidate(&candidate).unwrap();
        assert_eq!(
            decode_candidate::<IntMapModel>(&cand_bytes).unwrap(),
            candidate
        );

        let key_event = Event::Key(KeyDelta {
            key: candidate.key.clone(),
            author: candidate.revision,
            removed: vec![],
            added: vec![candidate.clone()],
        });
        let key_bytes = canonical_event(&key_event).unwrap();
        assert_eq!(decode_event::<IntMapModel>(&key_bytes).unwrap(), key_event);

        let merge_event = Event::Merge(Box::new(MergeDelta {
            collection: TestCollection,
            added: vec![candidate],
            observed: ExactContext { writers: vec![] },
        }));
        let merge_bytes = canonical_event(&merge_event).unwrap();
        assert_eq!(
            decode_event::<IntMapModel>(&merge_bytes).unwrap(),
            merge_event
        );
    }
}
