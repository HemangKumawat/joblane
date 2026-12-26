//! Bounded page/Form decoding. Other library decoders run under pdf_limit.
use crate::browser_install::Result;
use lopdf::{Document, Object, ObjectId};
use std::{collections::HashMap, io::Read, sync::Arc};
pub const LIMIT: usize = 8_000_000;
#[derive(Default)]
pub struct Decoded {
    cache: HashMap<ObjectId, Arc<Vec<u8>>>,
    bytes: usize,
}
impl Decoded {
    pub fn get(&mut self, doc: &Document, id: ObjectId) -> Result<Arc<Vec<u8>>> {
        if let Some(bytes) = self.cache.get(&id) {
            return Ok(bytes.clone());
        }
        let stream = doc.get_object(id)?.as_stream()?;
        let remaining = LIMIT - self.bytes;
        let filters = if stream.dict.has(b"Filter") {
            stream.filters()?
        } else {
            vec![]
        };
        let bytes = if filters.is_empty() {
            if stream.content.len() > remaining {
                return Err("PDF decoded stream budget exceeded".into());
            }
            stream.content.clone()
        } else {
            // ponytail: text streams support plain/Flate without predictors; reject other
            // encodings instead of calling an unbounded decoder. Add bounded filters as needed.
            if filters != [b"FlateDecode".as_slice()] {
                return Err("Unsupported PDF text compression; export a simpler PDF".into());
            }
            if let Ok(params) = stream.dict.get(b"DecodeParms") {
                let params = doc.dereference(params)?.1;
                let params = match params {
                    Object::Array(items) if items.len() == 1 => doc.dereference(&items[0])?.1,
                    _ => params,
                };
                if !matches!(params, Object::Null) {
                    let dict = params.as_dict()?;
                    if dict.has(b"Predictor") && dict.get(b"Predictor")?.as_i64()? != 1 {
                        return Err("Unsupported PDF text predictor; export a simpler PDF".into());
                    }
                }
            }
            let mut bytes = Vec::new();
            let bound = remaining as u64 + 1;
            // Tolerate corrupt streams as lopdf did (e.g. a bad adler32): retry raw deflate
            // without the zlib header/checksum, else keep the partial output. Both stay bounded.
            if flate2::read::ZlibDecoder::new(stream.content.as_slice())
                .take(bound)
                .read_to_end(&mut bytes)
                .is_err()
                && stream.content.len() > 2
            {
                let mut raw = Vec::new();
                if flate2::read::DeflateDecoder::new(&stream.content[2..])
                    .take(bound)
                    .read_to_end(&mut raw)
                    .is_ok()
                    || raw.len() > bytes.len()
                {
                    bytes = raw;
                }
            }
            if bytes.len() > remaining {
                return Err("PDF decoded stream budget exceeded".into());
            }
            bytes
        };
        self.bytes += bytes.len();
        let bytes = Arc::new(bytes);
        self.cache.insert(id, bytes.clone());
        Ok(bytes)
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn pages_are_bounded_and_shared_forms_decode_once() {
        let mut doc = Document::new();
        let mut stream = lopdf::Stream::new(lopdf::Dictionary::new(), vec![b' '; LIMIT + 1]);
        stream.compress().unwrap();
        let id = doc.add_object(stream);
        assert!(
            Decoded::default()
                .get(&doc, id)
                .unwrap_err()
                .to_string()
                .contains("budget exceeded")
        );
        let id = doc.add_object(lopdf::Stream::new(
            lopdf::Dictionary::new(),
            b"q Q".to_vec(),
        ));
        let mut decoded = Decoded::default();
        let first = decoded.get(&doc, id).unwrap();
        let second = decoded.get(&doc, id).unwrap();
        assert!(Arc::ptr_eq(&first, &second));
        assert_eq!(decoded.bytes, 3);
        // A bad adler32 checksum still decodes, as with lopdf's own fallback.
        let text = b"BT ET\n".repeat(100);
        let mut stream = lopdf::Stream::new(lopdf::Dictionary::new(), text.clone());
        stream.compress().unwrap();
        assert!(stream.filters().unwrap() == [b"FlateDecode".as_slice()]);
        *stream.content.last_mut().unwrap() ^= 0xff;
        let id = doc.add_object(stream);
        assert_eq!(*decoded.get(&doc, id).unwrap(), text);
    }
}
