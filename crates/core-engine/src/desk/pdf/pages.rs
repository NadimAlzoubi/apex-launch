//! Opening documents, and putting pages together in a new one.

use std::collections::{HashMap, HashSet, VecDeque};
use std::path::Path;
use std::sync::Arc;

use lopdf::encryption::crypt_filters::{Aes256CryptFilter, CryptFilter};
use lopdf::{
    Dictionary, Document, EncryptionState, EncryptionVersion, LoadOptions, Object, ObjectId, Permissions,
    StringFormat,
};

use super::super::{Form, Sheet};
use crate::folder::contents;

/// Page trees deeper than this are damaged or hostile.
const DEEPEST: usize = 64;
/// Taken from the parent when a page does not have them.
const INHERITED: [&[u8]; 4] = [b"Resources", b"MediaBox", b"CropBox", b"Rotate"];
pub const LOCKED: &str = "Protected with a password. Remove the password first";

/// Open a file, repairing it when needed. The result is not encrypted.
pub fn load(path: &Path, password: &str) -> Result<Document, String> {
    let data = std::fs::read(path).map_err(|e| format!("The file cannot be read: {e}"))?;
    let options =
        LoadOptions { password: (!password.is_empty()).then(|| password.into()), ..LoadOptions::default() };
    let locked = || if password.is_empty() { LOCKED } else { "The password is wrong" };
    let mut document = match Document::load_mem_with_options(&data, options) {
        Ok(document) => document,
        Err(lopdf::Error::InvalidPassword | lopdf::Error::Decryption(_)) => return Err(locked().into()),
        Err(_) => rebuild(&data)?,
    };
    if document.is_encrypted() {
        return Err(locked().into());
    }
    if document.get_pages().is_empty() {
        document = rebuild(&data)?;
    }
    Ok(document)
}

fn rebuild(data: &[u8]) -> Result<Document, String> {
    let options = LoadOptions { force_reconstruct: true, ..LoadOptions::default() };
    Document::load_mem_with_options(data, options)
        .ok()
        .filter(|d| !d.get_pages().is_empty())
        .ok_or_else(|| "This is not a PDF file, or it is damaged beyond repair".into())
}

/// The text of the whole file.
pub fn text(path: &Path) -> Result<String, String> {
    let mut data = Vec::new();
    // Rewritten first, so that repaired and unlocked files can be read as well.
    load(path, "")?.save_to(&mut data).map_err(|e| e.to_string())?;
    contents::pdf_text(&data).ok_or_else(|| "There is no text in it. The pages are probably pictures".into())
}

/// An entry of the page or of the nodes above it.
pub fn inherited(document: &Document, page: ObjectId, key: &[u8]) -> Option<Object> {
    let mut node = document.get_dictionary(page).ok()?;
    for _ in 0..DEEPEST {
        if let Ok(value) = node.get_deref(key, document)
            && !value.is_null()
        {
            return Some(value.clone());
        }
        node = node.get_deref(b"Parent", document).ok()?.as_dict().ok()?;
    }
    None
}

pub fn quarter_turns(document: &Document, page: ObjectId) -> u8 {
    let angle = inherited(document, page, b"Rotate").and_then(|r| r.as_float().ok()).unwrap_or(0.0);
    ((angle / 90.0).round() as i64).rem_euclid(4) as u8
}

pub fn rotate(document: &mut Document, chosen: &[u32], turn: u8) {
    let ids: Vec<ObjectId> = document.page_iter().collect();
    for id in chosen.iter().filter_map(|p| ids.get(*p as usize)) {
        let angle = i64::from((quarter_turns(document, *id) + turn) % 4) * 90;
        if let Ok(page) = document.get_dictionary_mut(*id) {
            page.set("Rotate", angle);
        }
    }
}

/// UTF-16 for anything but plain English, as PDF wants it.
pub fn text_string(text: &str) -> Object {
    if text.is_ascii() {
        return Object::string_literal(text);
    }
    let units = std::iter::once(0xFEFF).chain(text.encode_utf16()).flat_map(u16::to_be_bytes).collect();
    Object::String(units, StringFormat::Hexadecimal)
}

/// Builds a document from pages of others. Only what these pages use is
/// copied, so nothing of the left out pages stays in the file.
pub struct Assembler {
    out: Document,
    tree: ObjectId,
    pages: Vec<ObjectId>,
    catalog: Dictionary,
    form: Option<Dictionary>,
    form_fields: Vec<Object>,
    layers: Option<Dictionary>,
    /// Titles, and the number of pages before them.
    marks: Vec<(String, usize)>,
}

impl Default for Assembler {
    fn default() -> Self {
        let mut out = Document::with_version("1.4");
        let tree = out.new_object_id();
        Self {
            out,
            tree,
            pages: Vec::new(),
            catalog: Dictionary::new(),
            form: None,
            form_fields: Vec::new(),
            layers: None,
            marks: Vec::new(),
        }
    }
}

/// Copies objects of one source, giving them new numbers.
struct Copier<'a> {
    source: &'a Document,
    pages: HashSet<ObjectId>,
    new_ids: HashMap<ObjectId, ObjectId>,
    waiting: VecDeque<ObjectId>,
}

impl Copier<'_> {
    fn value(&mut self, out: &mut Document, value: &Object) -> Object {
        match value {
            Object::Reference(id) => {
                if let Some(new) = self.new_ids.get(id) {
                    return Object::Reference(*new);
                }
                // A link to a page that is not taken leads nowhere.
                if self.pages.contains(id) || !self.source.has_object(*id) {
                    return Object::Null;
                }
                let new = out.new_object_id();
                self.new_ids.insert(*id, new);
                self.waiting.push_back(*id);
                Object::Reference(new)
            }
            Object::Array(items) => Object::Array(items.iter().map(|i| self.value(out, i)).collect()),
            Object::Dictionary(dict) => Object::Dictionary(self.dict(out, dict)),
            Object::Stream(stream) => {
                let mut copy = stream.clone();
                copy.dict = self.dict(out, &stream.dict);
                Object::Stream(copy)
            }
            simple => simple.clone(),
        }
    }

    fn dict(&mut self, out: &mut Document, dict: &Dictionary) -> Dictionary {
        dict.iter().map(|(key, value)| (key.clone(), self.value(out, value))).collect()
    }

    fn drain(&mut self, out: &mut Document) {
        while let Some(id) = self.waiting.pop_front() {
            if let Ok(object) = self.source.get_object(id) {
                let copy = self.value(out, object);
                out.objects.insert(self.new_ids[&id], copy);
            }
        }
    }
}

impl Assembler {
    pub fn count(&self) -> usize {
        self.pages.len()
    }

    /// The next page gets a bookmark with this title.
    pub fn bookmark(&mut self, title: &str) {
        self.marks.push((title.into(), self.pages.len()));
    }

    /// `whole`: the result is still the same document, so its bookmarks,
    /// attachments and properties belong to it.
    pub fn add(&mut self, source: &Document, sheets: &[Sheet], whole: bool) {
        let ids: Vec<ObjectId> = source.page_iter().collect();
        let mut copier = Copier {
            source,
            pages: ids.iter().copied().collect(),
            new_ids: HashMap::new(),
            waiting: VecDeque::new(),
        };
        // All pages first, so that links between them find their new numbers.
        let chosen: Vec<(ObjectId, ObjectId, u8)> = sheets
            .iter()
            .filter_map(|sheet| {
                let old = *ids.get(sheet.page as usize)?;
                let new = self.out.new_object_id();
                copier.new_ids.entry(old).or_insert(new);
                Some((old, new, sheet.turn))
            })
            .collect();
        for (old, new, turn) in chosen {
            let Ok(page) = source.get_dictionary(old) else { continue };
            let mut page = page.clone();
            for key in [&b"Parent"[..], b"StructParents", b"B"] {
                page.remove(key);
            }
            for key in INHERITED {
                if !page.has(key)
                    && let Some(value) = inherited(source, old, key)
                {
                    page.set(key, value);
                }
            }
            let mut copy = copier.dict(&mut self.out, &page);
            copy.set("Parent", self.tree);
            if turn != 0 {
                copy.set("Rotate", i64::from((quarter_turns(source, old) + turn) % 4) * 90);
            }
            self.out.objects.insert(new, Object::Dictionary(copy));
            self.pages.push(new);
        }
        copier.drain(&mut self.out);
        self.add_catalog(source, &mut copier, whole);
        copier.drain(&mut self.out);
        if source.version > self.out.version {
            self.out.version.clone_from(&source.version);
        }
    }

    fn add_catalog(&mut self, source: &Document, copier: &mut Copier, whole: bool) {
        let Ok(catalog) = source.catalog() else { return };
        let get = |key: &[u8]| catalog.get_deref(key, source).ok().and_then(|v| v.as_dict().ok());
        if let Some(form) = get(b"AcroForm") {
            let fields = form.get_deref(b"Fields", source).and_then(Object::as_array);
            // Only fields that are on the pages taken.
            for field in fields.into_iter().flatten() {
                if let Object::Reference(id) = field
                    && let Some(new) = copier.new_ids.get(id)
                {
                    self.form_fields.push(Object::Reference(*new));
                }
            }
            if self.form.is_none() {
                let mut form = form.clone();
                for key in [&b"Fields"[..], b"XFA", b"CO", b"SigFlags"] {
                    form.remove(key);
                }
                self.form = Some(copier.dict(&mut self.out, &form));
            }
        }
        if let Some(layers) = get(b"OCProperties") {
            // Without this, hidden layers would become visible.
            let layers = copier.dict(&mut self.out, layers);
            match &mut self.layers {
                None => self.layers = Some(layers),
                Some(all) => {
                    append(all, &layers, b"OCGs");
                    let more = layers.get(b"D").and_then(Object::as_dict).cloned().unwrap_or_default();
                    if let Ok(state) = all.get_mut(b"D").and_then(Object::as_dict_mut) {
                        for key in [&b"ON"[..], b"OFF", b"Order", b"AS"] {
                            append(state, &more, key);
                        }
                    }
                }
            }
        }
        if whole {
            for key in [&b"Outlines"[..], b"Names", b"Dests", b"Metadata", b"Lang", b"ViewerPreferences"] {
                if let Ok(value) = catalog.get(key) {
                    let value = copier.value(&mut self.out, value);
                    self.catalog.set(key, value);
                }
            }
            if let Ok(info) = source.trailer.get(b"Info") {
                let info = copier.value(&mut self.out, info);
                self.out.trailer.set("Info", info);
            }
        }
    }

    pub fn finish(mut self) -> Document {
        let kids: Vec<Object> = self.pages.iter().map(|id| Object::Reference(*id)).collect();
        let mut tree = Dictionary::new();
        tree.set("Type", "Pages");
        tree.set("Count", kids.len() as i64);
        tree.set("Kids", kids);
        self.out.objects.insert(self.tree, Object::Dictionary(tree));

        let mut catalog = std::mem::take(&mut self.catalog);
        catalog.set("Type", "Catalog");
        catalog.set("Pages", self.tree);
        if let Some(mut form) = self.form.take().filter(|_| !self.form_fields.is_empty()) {
            form.set("Fields", std::mem::take(&mut self.form_fields));
            catalog.set("AcroForm", form);
        }
        if let Some(layers) = self.layers.take() {
            catalog.set("OCProperties", layers);
        }
        if !self.marks.is_empty() {
            let outlines = self.outlines();
            catalog.set("Outlines", outlines);
        }
        let root = self.out.add_object(catalog);
        self.out.trailer.set("Root", root);
        self.out
    }

    fn outlines(&mut self) -> ObjectId {
        let root = self.out.new_object_id();
        let marks: Vec<_> =
            self.marks.drain(..).filter_map(|(title, at)| Some((title, *self.pages.get(at)?))).collect();
        let ids: Vec<ObjectId> = marks.iter().map(|_| self.out.new_object_id()).collect();
        for (index, (title, page)) in marks.into_iter().enumerate() {
            let mut item = Dictionary::new();
            item.set("Title", text_string(&title));
            item.set("Parent", root);
            item.set("Dest", vec![page.into(), "Fit".into()]);
            if index > 0 {
                item.set("Prev", ids[index - 1]);
            }
            if let Some(next) = ids.get(index + 1) {
                item.set("Next", *next);
            }
            self.out.objects.insert(ids[index], Object::Dictionary(item));
        }
        let mut outlines = Dictionary::new();
        outlines.set("Type", "Outlines");
        outlines.set("Count", ids.len() as i64);
        if let (Some(first), Some(last)) = (ids.first(), ids.last()) {
            outlines.set("First", *first);
            outlines.set("Last", *last);
        }
        self.out.objects.insert(root, Object::Dictionary(outlines));
        root
    }
}

fn append(to: &mut Dictionary, from: &Dictionary, key: &[u8]) {
    let Ok(more) = from.get(key).and_then(Object::as_array).cloned() else { return };
    match to.get_mut(key).and_then(Object::as_array_mut) {
        Ok(list) => list.extend(more),
        Err(_) => to.set(key, more),
    }
}

pub fn protect(document: &mut Document, form: &Form) -> Result<(), String> {
    let failed = |e: lopdf::Error| format!("The file cannot be protected: {e}");
    let mut random = [0u8; 64];
    crate::os::random(&mut random)?;
    let (key, rest) = random.split_at(32);
    // Nobody knows it, so nobody can lift the restrictions by it.
    let owner: String = rest[..16].iter().map(|b| format!("{b:02x}")).collect();
    let id = Object::String(rest[16..].to_vec(), StringFormat::Hexadecimal);
    document.trailer.set("ID", vec![id.clone(), id]);
    let mut permissions = Permissions::all();
    if !form.is_on("print") {
        permissions.remove(Permissions::PRINTABLE | Permissions::PRINTABLE_IN_HIGH_QUALITY);
    }
    if !form.is_on("copy") {
        permissions.remove(Permissions::COPYABLE);
    }
    let filter: Arc<dyn CryptFilter> = Arc::new(Aes256CryptFilter);
    let version = EncryptionVersion::V5 {
        encrypt_metadata: true,
        crypt_filters: [(b"StdCF".to_vec(), filter)].into(),
        file_encryption_key: key,
        stream_filter: b"StdCF".to_vec(),
        string_filter: b"StdCF".to_vec(),
        owner_password: &owner,
        user_password: form.text("password"),
        permissions,
    };
    let state = EncryptionState::try_from(version).map_err(|e| {
        if form.text("password").is_ascii() {
            return failed(e);
        }
        "PDF does not allow a password that mixes Arabic with digits or Latin letters".into()
    })?;
    document.encrypt(&state).map_err(failed)?;
    if document.version.as_str() < "1.7" {
        document.version = "1.7".into();
    }
    Ok(())
}
