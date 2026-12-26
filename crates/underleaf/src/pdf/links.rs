use super::{Link, Target};
use crate::page::Rect;
use hayro::hayro_interpret::TransformExt;
use hayro::hayro_syntax::Pdf;
use hayro::hayro_syntax::object::{
    Array, Dict, MaybeRef, Name, ObjRef, Object, Rect as Box, String as Text,
};
use hayro::hayro_syntax::page::Page;
use hayro::kurbo::Point;
use std::collections::{HashMap, HashSet};

const DEPTH: usize = 32;

#[derive(Default)]
pub(super) struct Destinations {
    pages: HashMap<(u32, i32), usize>,
    names: HashMap<Vec<u8>, Target>,
}

impl Destinations {
    pub fn new(pdf: &Pdf) -> Self {
        let mut found = Self {
            pages: pdf
                .pages()
                .iter()
                .enumerate()
                .filter_map(|(index, page)| {
                    let id = page.raw().obj_id()?;
                    Some(((id.obj_number, id.gen_number), index))
                })
                .collect(),
            names: HashMap::new(),
        };
        let Some(catalog) = pdf.xref().get::<Dict<'_>>(pdf.xref().root_id()) else {
            return found;
        };
        if let Some(old) = catalog.get::<Dict<'_>>("Dests") {
            for name in old.keys() {
                if let Some(value) = old.get::<Object<'_>>(name.as_ref()) {
                    found.insert(pdf, name.as_ref(), value);
                }
            }
        }
        if let Some(root) = catalog
            .get::<Dict<'_>>("Names")
            .and_then(|names| names.get::<Dict<'_>>("Dests"))
        {
            found.walk(pdf, &root, 0, &mut HashSet::new());
        }
        found
    }

    fn walk(&mut self, pdf: &Pdf, node: &Dict<'_>, depth: usize, seen: &mut HashSet<(u32, i32)>) {
        let fresh = node
            .obj_id()
            .is_none_or(|id| seen.insert((id.obj_number, id.gen_number)));
        if depth > DEPTH || !fresh {
            return;
        }
        if let Some(pairs) = node.get::<Array<'_>>("Names") {
            let mut items = pairs.raw_iter().map(|item| resolve(pdf, item));
            while let (Some(key), Some(value)) = (items.next(), items.next()) {
                if let (Some(Object::String(key)), Some(value)) = (key, value) {
                    self.insert(pdf, key.as_bytes(), value);
                }
            }
        }
        if let Some(kids) = node.get::<Array<'_>>("Kids") {
            for kid in kids.raw_iter() {
                if let Some(Object::Dict(kid)) = resolve(pdf, kid) {
                    self.walk(pdf, &kid, depth + 1, seen);
                }
            }
        }
    }

    fn insert(&mut self, pdf: &Pdf, name: &[u8], value: Object<'_>) {
        if let Some(target) = self.explicit(pdf, value) {
            self.names.entry(name.to_vec()).or_insert(target);
        }
    }

    fn explicit(&self, pdf: &Pdf, value: Object<'_>) -> Option<Target> {
        let array = match value {
            Object::Array(array) => array,
            Object::Dict(dict) => dict.get::<Array<'_>>("D")?,
            _ => return None,
        };
        let index = match array.raw_iter().next()? {
            MaybeRef::Ref(ObjRef {
                obj_number,
                gen_number,
            }) => *self.pages.get(&(obj_number, gen_number))?,
            MaybeRef::NotRef(Object::Number(number)) => usize::try_from(number.as_i64()).ok()?,
            MaybeRef::NotRef(_) => return None,
        };
        let page = pdf.pages().get(index)?;
        let mut rest = array.raw_iter().skip(1).map(|item| resolve(pdf, item));
        let kind = match rest.next().flatten() {
            Some(Object::Name(name)) => name,
            _ => {
                return Some(Target::Page {
                    page: index,
                    x: None,
                    y: None,
                });
            }
        };
        let numbers: Vec<Option<f64>> = rest
            .map(|item| match item {
                Some(Object::Number(number)) => Some(number.as_f64()),
                _ => None,
            })
            .collect();
        let number = |k: usize| numbers.get(k).copied().flatten();
        let (x, y) = match kind.as_ref() {
            b"XYZ" => (number(0), number(1)),
            b"FitH" | b"FitBH" => (None, number(0)),
            b"FitV" | b"FitBV" => (number(0), None),
            b"FitR" => (number(0), number(3)),
            _ => (None, None),
        };
        let (x, y) = place(page, x, y);
        Some(Target::Page { page: index, x, y })
    }

    fn target(&self, pdf: &Pdf, value: Object<'_>) -> Option<Target> {
        match value {
            Object::String(name) => self.names.get(name.as_bytes()).cloned(),
            Object::Name(name) => self.names.get::<[u8]>(name.as_ref()).cloned(),
            other => self.explicit(pdf, other),
        }
    }
}

fn resolve<'a>(pdf: &'a Pdf, item: MaybeRef<Object<'a>>) -> Option<Object<'a>> {
    match item {
        MaybeRef::Ref(id) => pdf.xref().get(id.into()),
        MaybeRef::NotRef(object) => Some(object),
    }
}

fn place(page: &Page<'_>, x: Option<f64>, y: Option<f64>) -> (Option<f32>, Option<f32>) {
    let transform = page.initial_transform(true).to_kurbo();
    let at = transform * Point::new(x.unwrap_or(0.0), y.unwrap_or(0.0));
    let upright = transform.as_coeffs()[0].abs() > 0.5;
    let (width, height) = page.render_dimensions();
    let (has_x, has_y) = if upright { (x, y) } else { (y, x) };
    (
        has_x.map(|_| (at.x as f32).clamp(0.0, width)),
        has_y.map(|_| (at.y as f32).clamp(0.0, height)),
    )
}

pub(super) fn links(pdf: &Pdf, destinations: &Destinations, page: &Page<'_>) -> Vec<Link> {
    let Some(annotations) = page.raw().get::<Array<'_>>("Annots") else {
        return Vec::new();
    };
    let transform = page.initial_transform(true).to_kurbo();
    annotations
        .raw_iter()
        .filter_map(|annotation| {
            let Object::Dict(annotation) = resolve(pdf, annotation)? else {
                return None;
            };
            if annotation.get::<Name<'_>>("Subtype")?.as_ref() != b"Link" {
                return None;
            }
            let area = annotation.get::<Box>("Rect")?;
            let target = if let Some(action) = annotation.get::<Dict<'_>>("A") {
                match action.get::<Name<'_>>("S")?.as_ref() {
                    b"URI" => {
                        let uri = action.get::<Text<'_>>("URI")?;
                        Target::Uri(String::from_utf8_lossy(uri.as_bytes()).into_owned())
                    }
                    b"GoTo" => destinations.target(pdf, action.get::<Object<'_>>("D")?)?,
                    _ => return None,
                }
            } else {
                destinations.target(pdf, annotation.get::<Object<'_>>("Dest")?)?
            };
            let a = transform * Point::new(area.x0, area.y0);
            let b = transform * Point::new(area.x1, area.y1);
            Some(Link {
                rect: Rect {
                    x0: a.x.min(b.x) as f32,
                    y0: a.y.min(b.y) as f32,
                    x1: a.x.max(b.x) as f32,
                    y1: a.y.max(b.y) as f32,
                },
                target,
            })
        })
        .collect()
}
