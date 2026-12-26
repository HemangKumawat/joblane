//! Small input-side patch for pdf-extract 0.12.1: lower Forms and quote operators
//! to its supported operators. Keep its font/CMap decoder; add no second PDF engine.
use crate::browser_install::Result;
use lopdf::{
    Dictionary, Document, Object,
    content::{Content, Operation},
};
use std::collections::HashMap;

fn resolve<'a>(doc: &'a Document, object: &'a Object) -> Result<&'a Object> {
    Ok(doc.dereference(object)?.1)
}

fn inherited(doc: &Document, id: lopdf::ObjectId, key: &[u8]) -> Result<Object> {
    let mut current = id;
    for _ in 0..32 {
        let dict = doc.get_dictionary(current)?;
        if let Ok(value) = dict.get(key) {
            return Ok(resolve(doc, value)?.clone());
        }
        current = dict.get(b"Parent")?.as_reference()?;
    }
    Err("PDF page ancestry too deep".into())
}

fn spend(bytes: &mut usize, extra: usize) -> Result<()> {
    *bytes = bytes
        .checked_add(extra)
        .filter(|n| *n <= 8_000_000)
        .ok_or("PDF Form expansion too large")?;
    Ok(())
}
fn copied(value: &Object, bytes: &mut usize, depth: usize) -> Result<()> {
    if depth > 16 {
        return Err("PDF Form expansion too large".into());
    }
    spend(bytes, size_of::<Object>())?;
    match value {
        Object::Name(v) | Object::String(v, _) => spend(bytes, v.len())?,
        Object::Array(v) => {
            for item in v {
                copied(item, bytes, depth + 1)?;
            }
        }
        Object::Stream(v) => spend(bytes, v.content.len())?,
        _ => {}
    }
    let dict = match value {
        Object::Dictionary(v) => Some(v),
        Object::Stream(v) => Some(&v.dict),
        _ => None,
    };
    if let Some(dict) = dict {
        for (name, value) in dict {
            spend(bytes, name.len() + size_of::<Vec<u8>>())?;
            copied(value, bytes, depth + 1)?;
        }
    }
    Ok(())
}

struct Lower<'a> {
    doc: &'a Document,
    resources: Dictionary,
    operations: Vec<Operation>,
    bytes: usize,
    scope: usize,
    decoded: &'a mut crate::pdf_streams::Decoded,
}
impl Lower<'_> {
    fn emit(&mut self, operator: &str, operands: Vec<Object>) -> Result<()> {
        if self.operations.len() >= 200_000 {
            return Err("Too many PDF operations".into());
        }
        self.operations.push(Operation::new(operator, operands));
        Ok(())
    }
    fn stream(&mut self, bytes: &[u8], resources: &Dictionary, depth: usize) -> Result<()> {
        spend(&mut self.bytes, bytes.len())?;
        if depth > 16 {
            return Err("PDF Form expansion too large".into());
        }
        self.scope += 1;
        let scope = self.scope;
        let mut names = HashMap::new();
        for category in [
            "Font",
            "ExtGState",
            "ColorSpace",
            "Pattern",
            "Shading",
            "Properties",
        ] {
            if let Ok(entries) = resources.get(category.as_bytes()) {
                if !self.resources.has(category.as_bytes()) {
                    self.resources.set(category, Dictionary::new());
                }
                for (name, value) in resolve(self.doc, entries)?.as_dict()? {
                    let unique = format!("JL{scope}_{}", names.len()).into_bytes();
                    // Both scoped dictionaries/maps own names and entries; charge before cloning.
                    spend(
                        &mut self.bytes,
                        name.len() * 2 + unique.len() * 2 + size_of::<(Vec<u8>, Object)>() * 2,
                    )?;
                    copied(value, &mut self.bytes, 0)?;
                    self.resources
                        .get_mut(category.as_bytes())?
                        .as_dict_mut()?
                        .set(unique.clone(), value.clone());
                    names.insert((category, name.clone()), unique);
                }
            }
        }
        for mut op in Content::decode(bytes)?.operations {
            let category = match op.operator.as_str() {
                "Tf" => "Font",
                "gs" => "ExtGState",
                "CS" | "cs" => "ColorSpace",
                "SCN" | "scn" => "Pattern",
                "sh" => "Shading",
                "BDC" | "DP" => "Properties",
                _ => "",
            };
            for value in &mut op.operands {
                if let Object::Name(name) = value {
                    if let Some(unique) = names.get(&(category, name.clone())) {
                        *name = unique.clone();
                    } else if category == "Font" {
                        return Err("Unknown PDF font".into());
                    }
                }
            }
            match op.operator.as_str() {
                "Do" => {
                    let name = op
                        .operands
                        .first()
                        .ok_or("Missing XObject name")?
                        .as_name()?;
                    let objects = resolve(self.doc, resources.get(b"XObject")?)?.as_dict()?;
                    let (id, object) = self.doc.dereference(objects.get(name)?)?;
                    let form = object.as_stream()?;
                    // Image streams contain no text. Never feed image bytes to the content parser.
                    if form.dict.get(b"Subtype")?.as_name()? != b"Form" {
                        continue;
                    }
                    self.emit("q", vec![])?;
                    if let Ok(matrix) = form.dict.get(b"Matrix") {
                        let matrix = resolve(self.doc, matrix)?.as_array()?;
                        if matrix.len() != 6 || matrix.iter().any(|v| v.as_float().is_err()) {
                            return Err("Invalid PDF Form matrix".into());
                        }
                        self.emit("cm", matrix.clone())?;
                    }
                    let own = form
                        .dict
                        .get(b"Resources")
                        .ok()
                        .map(|v| resolve(self.doc, v))
                        .transpose()?;
                    let resources = own.map(Object::as_dict).transpose()?.unwrap_or(resources);
                    let content = self
                        .decoded
                        .get(self.doc, id.ok_or("PDF Form must be an indirect object")?)?;
                    self.stream(&content, resources, depth + 1)?;
                    self.emit("Q", vec![])?;
                }
                "'" | "\"" => {
                    if op.operator == "\"" {
                        if op.operands.len() != 3 {
                            return Err("Invalid PDF quote operands".into());
                        }
                        self.emit("Tw", vec![op.operands[0].clone()])?;
                        self.emit("Tc", vec![op.operands[1].clone()])?;
                    } else if op.operands.len() != 1 {
                        return Err("Invalid PDF quote operand".into());
                    }
                    self.emit("T*", vec![])?;
                    self.emit(
                        "Tj",
                        vec![op.operands.pop().ok_or("Missing PDF quote text")?],
                    )?;
                }
                _ => self.emit(&op.operator, op.operands)?,
            }
        }
        Ok(())
    }
}

pub fn patch(doc: &mut Document) -> Result<()> {
    let mut decoded = crate::pdf_streams::Decoded::default();
    for id in doc.get_pages().into_values() {
        let resources =
            inherited(doc, id, b"Resources").unwrap_or(Object::Dictionary(Dictionary::new()));
        let mut content = Vec::new();
        for stream in doc.get_page_contents(id) {
            let bytes = decoded.get(doc, stream)?;
            if content.len() + bytes.len() + 1 > crate::pdf_streams::LIMIT {
                return Err("PDF decoded stream budget exceeded".into());
            }
            content.extend_from_slice(&bytes);
            content.push(b'\n');
        }
        let mut lower = Lower {
            doc,
            resources: Dictionary::new(),
            operations: vec![],
            bytes: 0,
            scope: 0,
            decoded: &mut decoded,
        };
        lower.stream(&content, resources.as_dict()?, 0)?;
        let bytes = Content {
            operations: lower.operations,
        }
        .encode()?;
        let resources = lower.resources;
        // All Form calls have been lowered; resource-scoped font names are now unique.
        let stream = doc.add_object(lopdf::Stream::new(Dictionary::new(), bytes));
        let page = doc.get_object_mut(id)?.as_dict_mut()?;
        page.set("Contents", stream);
        page.set("Resources", resources);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn inherited_resources_have_a_bounded_copy_budget() {
        let mut doc =
            Document::load_mem(include_bytes!("../tests/rrsi/train-07-form.pdf")).unwrap();
        let page = *doc.get_pages().values().next().unwrap();
        let font = doc.add_object(lopdf::dictionary! {
            "Type" => "Font", "Subtype" => "Type1", "BaseFont" => "Helvetica"
        });
        let mut fonts = Dictionary::new();
        for i in 0..10_000 {
            fonts.set(format!("F{i}"), font);
        }
        let mut forms = Dictionary::new();
        for i in 0..12 {
            let content = if i == 11 {
                String::new()
            } else {
                format!("/Form{} Do", i + 1)
            };
            let id = doc.add_object(lopdf::Stream::new(
                lopdf::dictionary! {"Subtype" => "Form"},
                content.into_bytes(),
            ));
            forms.set(format!("Form{i}"), id);
        }
        let stream = doc.add_object(lopdf::Stream::new(Dictionary::new(), b"/Form0 Do".to_vec()));
        let page = doc.get_object_mut(page).unwrap().as_dict_mut().unwrap();
        page.set(
            "Resources",
            lopdf::dictionary! {"Font" => fonts, "XObject" => forms},
        );
        page.set("Contents", stream);
        let mut original = Vec::new();
        doc.save_to(&mut original).unwrap();
        assert!(
            original.len() < 2_000_000,
            "synthetic input stays within the upload limit"
        );
        let error =
            patch(&mut doc).expect_err("inherited dictionary copies must consume the byte budget");
        assert!(
            error.to_string().contains("PDF Form expansion too large"),
            "{error}"
        );
    }
}

#[cfg(test)]
mod bomb_tests {
    use super::*;
    #[test]
    fn compressed_form_bomb_is_rejected_at_the_decode_budget() {
        bomb(false);
    }
    #[test]
    fn compressed_page_bomb_is_rejected_at_the_decode_budget() {
        bomb(true);
    }
    fn bomb(page_bomb: bool) {
        let mut doc =
            Document::load_mem(include_bytes!("../tests/rrsi/train-07-form.pdf")).unwrap();
        let page = *doc.get_pages().values().next().unwrap();
        let mut form = lopdf::Stream::new(
            lopdf::dictionary! {"Subtype" => "Form"},
            vec![b' '; 16_000_000],
        );
        form.compress().unwrap();
        assert!(form.content.len() < 20_000);
        let form = doc.add_object(form);
        let stream = doc.add_object(lopdf::Stream::new(Dictionary::new(), b"/Bomb Do".to_vec()));
        let page = doc.get_object_mut(page).unwrap().as_dict_mut().unwrap();
        page.set(
            "Resources",
            lopdf::dictionary! {"XObject" => lopdf::dictionary! {"Bomb" => form}},
        );
        page.set("Contents", if page_bomb { form } else { stream });
        let mut pdf = Vec::new();
        doc.save_to(&mut pdf).unwrap();
        assert!(pdf.len() < 2_000_000);
        let mut doc = Document::load_mem(&pdf).unwrap();
        let start = std::time::Instant::now();
        let error = patch(&mut doc).expect_err("compressed Form exceeds decode budget");
        assert!(
            error
                .to_string()
                .contains("PDF decoded stream budget exceeded"),
            "{error}"
        );
        assert!(start.elapsed() < std::time::Duration::from_secs(2));
    }
}
