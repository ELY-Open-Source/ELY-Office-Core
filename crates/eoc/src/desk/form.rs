//! Operations by name with named fields. Edit manifests and the C interface read the same ones here.
//!
//! Numbers of objects, comments, rows and columns count from 0, positions of sheets and slides from 1.

use std::num::NonZeroU32;
use std::ops::Range;

use super::{Figure, Operation, Selected};
use crate::model::{
    AlignTo, Alignment, AnimationDirection, CellAddress, CellRange, CellValue, Comment, CommentId,
    CommentReply, CommentTarget, Crop, CustomShow, Emphasis, Format, LayerOrder, Ligatures,
    MatchSize, MorphMode, ObjectId, PageMove, ParagraphFormat, RevealPattern, Script, Segment,
    SheetVisibility, ShowAction, ShowKind, ShowPages, ShowSetup, SlideAlign, SlideAxis, SlideId,
    SlideRect, SlideResize, SlideSection, SlideSetup, SlideSize, SlideTransition, Strike, Style,
    StyleId, TransitionEffect, TransitionSpeed, Underline, VectorPath,
};
use crate::table::edit::{Axis, Resize};
use crate::table::formula::{self, ExpressionKind};
use crate::table::remap::SortKey;
use crate::{Credential, EditTarget};

/// The value of a field before the operation gives it a type.
#[derive(Clone, Debug, PartialEq)]
pub enum Value {
    Nothing,
    Boolean(bool),
    Whole(i128),
    Number(f64),
    Text(String),
    Bytes(Vec<u8>),
    /// A key. It is cleared when it is dropped, and never printed.
    Secret(Credential),
    List(Vec<Value>),
    Record(Vec<(String, Value)>),
}

/// Why fields do not form an operation.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Misfit {
    /// No operation has this name.
    Name,
    /// A field that the operation does not have, or that comes twice.
    Extra,
    /// This field is missing or holds another kind of value.
    Field(&'static str),
    /// A path without the table it begins at.
    Path,
    /// Not the name or the numbers of a cell or a range.
    Range,
    /// The values are not as many as the cells of the range.
    RangeSize { rows: u32, columns: u32 },
    /// A color, a size or a format without any change.
    Format,
    /// Text in a cell has no formats of its own here.
    CellFormat,
    /// Positions of sheets and slides begin with 1.
    Position,
}

/// From a table to one block in one of its cells.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Step {
    pub row: u32,
    pub column: u32,
    pub block: usize,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Sheet<'a> {
    Number(u64),
    Name(&'a str),
}

/// Text that an operation names. Without bytes it is the whole text.
#[derive(Clone, Debug, PartialEq)]
pub enum TextPlace<'a> {
    Bookmark(&'a str),
    Object(ObjectId, Option<Range<usize>>),
    Cell {
        sheet: Sheet<'a>,
        row: u32,
        column: u32,
        bytes: Option<Range<usize>>,
    },
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum TextUse<'a> {
    /// `from` is the text that must be there now.
    Replace { from: Option<&'a str>, to: &'a str },
    /// The text stays and gets a format or a comment.
    Keep,
}

/// What the numbers and names of a caller stand for.
pub trait Places {
    type Error: From<Misfit>;

    /// A field of the right kind holds a value that no operation takes.
    fn refuse(&mut self, misfit: Misfit) -> Result<(), Self::Error> {
        Err(misfit.into())
    }

    fn object(&mut self, number: u64, path: &[Step]) -> Result<ObjectId, Self::Error>;
    fn sheet(&mut self, sheet: Sheet<'_>) -> Result<ObjectId, Self::Error>;
    fn slide(&mut self, number: u64) -> Result<SlideId, Self::Error>;
    fn style(&mut self, number: u64) -> Result<StyleId, Self::Error>;
    fn comment(&mut self, number: u64) -> Result<CommentId, Self::Error>;

    /// The key of a protected part. A caller that has it from somewhere else refuses the field.
    fn key(&mut self, given: Option<&Value>) -> Result<Option<Credential>, Self::Error> {
        match given {
            None | Some(Value::Nothing) => Ok(None),
            Some(Value::Secret(key)) => Ok(Some(key.clone())),
            Some(_) => Err(Misfit::Field("key").into()),
        }
    }

    fn text(
        &mut self,
        place: TextPlace<'_>,
        purpose: TextUse<'_>,
    ) -> Result<(EditTarget, Range<usize>), Self::Error>;
}

/// Accepts every place and value, to check the fields alone.
struct Anywhere;

impl Places for Anywhere {
    type Error = Misfit;

    fn refuse(&mut self, _: Misfit) -> Result<(), Misfit> {
        Ok(())
    }

    fn object(&mut self, number: u64, _: &[Step]) -> Result<ObjectId, Misfit> {
        Ok(ObjectId::from_value(number))
    }

    fn sheet(&mut self, _: Sheet<'_>) -> Result<ObjectId, Misfit> {
        Ok(ObjectId::from_value(0))
    }

    fn slide(&mut self, number: u64) -> Result<SlideId, Misfit> {
        Ok(SlideId::from_value(number))
    }

    fn style(&mut self, number: u64) -> Result<StyleId, Misfit> {
        Ok(StyleId::from_value(number))
    }

    fn comment(&mut self, number: u64) -> Result<CommentId, Misfit> {
        Ok(CommentId::from_value(number))
    }

    fn text(
        &mut self,
        place: TextPlace<'_>,
        _: TextUse<'_>,
    ) -> Result<(EditTarget, Range<usize>), Misfit> {
        let table = ObjectId::from_value(0);
        Ok(match place {
            TextPlace::Bookmark(_) => (EditTarget::Object(table), 0..0),
            TextPlace::Object(id, bytes) => (EditTarget::Object(id), bytes.unwrap_or_default()),
            TextPlace::Cell {
                row, column, bytes, ..
            } => {
                let cell = CellAddress { table, row, column };
                (EditTarget::Cell(cell), bytes.unwrap_or_default())
            }
        })
    }
}

/// Finds missing, unknown and mistyped fields. Reading them for a document can still refuse a value.
pub fn check(name: &str, fields: &[(String, Value)]) -> Result<(), Misfit> {
    read(name, fields, &mut Anywhere).map(drop)
}

/// The cells that a name such as `B2:C9`, `3:4` or `D` means, or `None` for anything else.
pub fn cells(table: ObjectId, name: &str) -> Option<CellRange> {
    let parsed = formula::parse(&format!("={name}")).ok()?;
    let ExpressionKind::Reference(at) = parsed.nodes()[parsed.root()].kind else {
        return None;
    };
    let reference = &parsed.references()[at];
    if reference.qualifier.is_some() {
        return None;
    }
    reference.range(table)
}

fn area<P: Places>(table: ObjectId, value: &Value, places: &mut P) -> Result<CellRange, P::Error> {
    let found = match value {
        Value::Text(name) => cells(table, name),
        Value::List(numbers) => {
            let numbers: Vec<u32> = all(numbers, "range")?;
            <[u32; 4]>::try_from(numbers).ok().map(
                |[first_row, first_column, row_count, column_count]| CellRange {
                    table,
                    first_row,
                    first_column,
                    row_count,
                    column_count,
                },
            )
        }
        _ => return Err(Misfit::Field("range").into()),
    };
    if found.is_none() {
        places.refuse(Misfit::Range)?;
    }
    Ok(found.unwrap_or(CellRange {
        table,
        first_row: 0,
        first_column: 0,
        row_count: 1,
        column_count: 1,
    }))
}

fn single<P: Places>(
    table: ObjectId,
    value: &Value,
    places: &mut P,
) -> Result<CellAddress, P::Error> {
    let found = match value {
        Value::Text(name) => cells(table, name)
            .filter(|range| (range.row_count, range.column_count) == (1, 1))
            .map(|range| [range.first_row, range.first_column]),
        Value::List(numbers) => all(numbers, "cell")?.try_into().ok(),
        _ => return Err(Misfit::Field("cell").into()),
    };
    if found.is_none() {
        places.refuse(Misfit::Range)?;
    }
    let [row, column] = found.unwrap_or_default();
    Ok(CellAddress { table, row, column })
}

fn all(numbers: &[Value], name: &'static str) -> Result<Vec<u32>, Misfit> {
    numbers.iter().map(|value| whole(value, name)).collect()
}

fn whole<T: TryFrom<i128>>(value: &Value, name: &'static str) -> Result<T, Misfit> {
    let Value::Whole(number) = value else {
        return Err(Misfit::Field(name));
    };
    T::try_from(*number).map_err(|_| Misfit::Field(name))
}

fn text<'a>(value: &'a Value, name: &'static str) -> Result<&'a str, Misfit> {
    match value {
        Value::Text(text) => Ok(text),
        _ => Err(Misfit::Field(name)),
    }
}

/// A type that a field can hold.
trait Form: Sized {
    fn read<P: Places>(value: &Value, name: &'static str, places: &mut P)
    -> Result<Self, P::Error>;

    /// What a field that is not there stands for.
    fn absent() -> Option<Self> {
        None
    }
}

/// The fields of one record. Every one is taken once.
struct Fields<'a> {
    list: &'a [(String, Value)],
    taken: Vec<bool>,
}

impl<'a> Fields<'a> {
    fn new(list: &'a [(String, Value)]) -> Self {
        Self {
            list,
            taken: vec![false; list.len()],
        }
    }

    fn of(value: &'a Value, name: &'static str) -> Result<Self, Misfit> {
        match value {
            Value::Record(list) => Ok(Self::new(list)),
            _ => Err(Misfit::Field(name)),
        }
    }

    fn has(&self, name: &str) -> bool {
        self.list.iter().any(|(key, _)| key == name)
    }

    fn find(&mut self, name: &str) -> Option<&'a Value> {
        let at = self.list.iter().position(|(key, _)| key == name)?;
        self.taken[at] = true;
        Some(&self.list[at].1)
    }

    fn need(&mut self, name: &'static str) -> Result<&'a Value, Misfit> {
        self.find(name).ok_or(Misfit::Field(name))
    }

    fn take<T: Form, P: Places>(
        &mut self,
        name: &'static str,
        places: &mut P,
    ) -> Result<T, P::Error> {
        match self.find(name) {
            Some(value) => T::read(value, name, places),
            None => T::absent().ok_or_else(|| Misfit::Field(name).into()),
        }
    }

    /// A second field of the same name was not taken either.
    fn end(self) -> Result<(), Misfit> {
        if self.taken.contains(&false) {
            return Err(Misfit::Extra);
        }
        Ok(())
    }

    /// The object of this field, or the block that `path` reaches in its cells.
    fn some_object<P: Places>(
        &mut self,
        name: &'static str,
        places: &mut P,
    ) -> Result<Option<ObjectId>, P::Error> {
        let number: Option<u64> = self.take(name, places)?;
        let path: Option<Vec<Step>> = self.take("path", places)?;
        let path = path.unwrap_or_default();
        match number {
            Some(number) => places.object(number, &path).map(Some),
            None if path.is_empty() => Ok(None),
            None => places.refuse(Misfit::Path).map(|()| None),
        }
    }

    fn object<P: Places>(
        &mut self,
        name: &'static str,
        places: &mut P,
    ) -> Result<ObjectId, P::Error> {
        self.some_object(name, places)?
            .ok_or_else(|| Misfit::Field(name).into())
    }

    fn some_sheet<P: Places>(&mut self, places: &mut P) -> Result<Option<ObjectId>, P::Error> {
        match self.find("sheet") {
            None | Some(Value::Nothing) => Ok(None),
            Some(value) => places.sheet(sheet(value)?).map(Some),
        }
    }

    fn sheet<P: Places>(&mut self, places: &mut P) -> Result<ObjectId, P::Error> {
        self.some_sheet(places)?
            .ok_or_else(|| Misfit::Field("sheet").into())
    }

    fn key<P: Places>(&mut self, places: &mut P) -> Result<Option<Credential>, P::Error> {
        places.key(self.find("key"))
    }

    /// A sheet, or a table among the objects of a document.
    fn table<P: Places>(&mut self, places: &mut P) -> Result<ObjectId, P::Error> {
        if self.has("object") {
            self.object("object", places)
        } else {
            self.sheet(places)
        }
    }

    fn area<P: Places>(&mut self, places: &mut P) -> Result<CellRange, P::Error> {
        let table = self.table(places)?;
        area(table, self.need("range")?, places)
    }

    fn cell<P: Places>(&mut self, places: &mut P) -> Result<CellAddress, P::Error> {
        let table = self.table(places)?;
        single(table, self.need("cell")?, places)
    }

    /// Positions of sheets and slides begin with 1.
    fn position<P: Places>(
        &mut self,
        name: &'static str,
        places: &mut P,
    ) -> Result<usize, P::Error> {
        let number: usize = self.take(name, places)?;
        if number == 0 {
            places.refuse(Misfit::Position)?;
        }
        Ok(number.saturating_sub(1))
    }

    fn text<P: Places>(
        mut self,
        places: &mut P,
        purpose: TextUse<'_>,
    ) -> Result<(EditTarget, Range<usize>), P::Error> {
        let place = if let Some(name) = self.find("bookmark") {
            TextPlace::Bookmark(text(name, "bookmark")?)
        } else if self.has("cell") {
            let at = single(ObjectId::from_value(0), self.need("cell")?, places)?;
            TextPlace::Cell {
                sheet: sheet(self.need("sheet")?)?,
                row: at.row,
                column: at.column,
                bytes: self.take("bytes", places)?,
            }
        } else {
            let object = self.object("object", places)?;
            TextPlace::Object(object, self.take("bytes", places)?)
        };
        self.end()?;
        places.text(place, purpose)
    }

    fn comment<P: Places>(&mut self, places: &mut P) -> Result<Comment, P::Error> {
        Ok(Comment {
            target: self.take("target", places)?,
            author: self.take("author", places)?,
            created_unix_ms: self.take("created_unix_ms", places)?,
            text: self.take("text", places)?,
        })
    }

    fn style<P: Places>(&mut self, places: &mut P) -> Result<Style, P::Error> {
        Ok(Style {
            parent: self.take("parent", places)?,
            format: self.take("format", places)?,
        })
    }

    fn selected<P: Places>(&mut self, places: &mut P) -> Result<Selected, P::Error> {
        Ok(Selected {
            slide: self.take("slide", places)?,
            objects: self.take("objects", places)?,
        })
    }
}

fn sheet(value: &Value) -> Result<Sheet<'_>, Misfit> {
    match value {
        Value::Text(name) => Ok(Sheet::Name(name)),
        _ => Ok(Sheet::Number(whole(value, "sheet")?)),
    }
}

macro_rules! wholes {
    ($($type:ty),+) => {$(
        impl Form for $type {
            fn read<P: Places>(value: &Value, name: &'static str, _: &mut P) -> Result<Self, P::Error> {
                Ok(whole(value, name)?)
            }
        }
    )+};
}

wholes!(u8, u16, u32, u64, usize, i32, i64);

macro_rules! numbered {
    ($($type:ty => $find:ident),+) => {$(
        impl Form for $type {
            fn read<P: Places>(value: &Value, name: &'static str, places: &mut P) -> Result<Self, P::Error> {
                places.$find(whole(value, name)?)
            }
        }
    )+};
}

numbered!(SlideId => slide, StyleId => style, CommentId => comment);

macro_rules! records {
    ($($type:ty { $($field:ident),+ })+) => {$(
        impl Form for $type {
            fn read<P: Places>(value: &Value, name: &'static str, places: &mut P) -> Result<Self, P::Error> {
                let mut fields = Fields::of(value, name)?;
                let record = Self { $($field: fields.take(stringify!($field), places)?),+ };
                fields.end()?;
                Ok(record)
            }
        }
    )+};
}

/// A choice without fields is its name. One with fields is a record whose `kind` is the name.
macro_rules! choices {
    ($($type:ty { $($name:literal => $variant:ident $({ $($field:tt: $key:ident),+ })?),+ $(,)? })+) => {$(
        impl Form for $type {
            #[allow(unused_mut, unused_variables)]
            fn read<P: Places>(value: &Value, name: &'static str, places: &mut P) -> Result<Self, P::Error> {
                let (kind, mut fields) = match value {
                    Value::Text(kind) => (kind.as_str(), Fields::new(&[])),
                    _ => {
                        let mut fields = Fields::of(value, name)?;
                        (text(fields.need("kind")?, "kind")?, fields)
                    }
                };
                let choice = match kind {
                    $($name => Self::$variant {
                        $($($field: fields.take(stringify!($key), places)?),+)?
                    },)+
                    _ => return Err(Misfit::Field(name).into()),
                };
                fields.end()?;
                Ok(choice)
            }
        }
    )+};
}

impl Form for bool {
    fn read<P: Places>(value: &Value, name: &'static str, _: &mut P) -> Result<Self, P::Error> {
        match value {
            Value::Boolean(value) => Ok(*value),
            _ => Err(Misfit::Field(name).into()),
        }
    }
}

impl Form for String {
    fn read<P: Places>(value: &Value, name: &'static str, _: &mut P) -> Result<Self, P::Error> {
        Ok(text(value, name)?.to_owned())
    }
}

impl Form for NonZeroU32 {
    fn read<P: Places>(value: &Value, name: &'static str, _: &mut P) -> Result<Self, P::Error> {
        Ok(Self::new(whole(value, name)?).ok_or(Misfit::Field(name))?)
    }
}

impl<T: Form> Form for Option<T> {
    fn read<P: Places>(
        value: &Value,
        name: &'static str,
        places: &mut P,
    ) -> Result<Self, P::Error> {
        match value {
            Value::Nothing => Ok(None),
            _ => T::read(value, name, places).map(Some),
        }
    }

    fn absent() -> Option<Self> {
        Some(None)
    }
}

impl<T: Form> Form for Vec<T> {
    fn read<P: Places>(
        value: &Value,
        name: &'static str,
        places: &mut P,
    ) -> Result<Self, P::Error> {
        let Value::List(items) = value else {
            return Err(Misfit::Field(name).into());
        };
        items
            .iter()
            .map(|item| T::read(item, name, places))
            .collect()
    }
}

/// The bytes of a file, which only callers with memory to lend can give.
struct Bytes(Vec<u8>);

impl Form for Bytes {
    fn read<P: Places>(value: &Value, name: &'static str, _: &mut P) -> Result<Self, P::Error> {
        match value {
            Value::Bytes(bytes) => Ok(Self(bytes.clone())),
            _ => Err(Misfit::Field(name).into()),
        }
    }
}

impl Form for ObjectId {
    fn read<P: Places>(
        value: &Value,
        name: &'static str,
        places: &mut P,
    ) -> Result<Self, P::Error> {
        places.object(whole(value, name)?, &[])
    }
}

impl Form for [i64; 2] {
    fn read<P: Places>(value: &Value, name: &'static str, _: &mut P) -> Result<Self, P::Error> {
        match value {
            Value::List(items) if items.len() == 2 => {
                Ok([whole(&items[0], name)?, whole(&items[1], name)?])
            }
            _ => Err(Misfit::Field(name).into()),
        }
    }
}

impl Form for Range<usize> {
    fn read<P: Places>(value: &Value, name: &'static str, _: &mut P) -> Result<Self, P::Error> {
        match value {
            Value::List(items) if items.len() == 2 => {
                Ok(whole(&items[0], name)?..whole(&items[1], name)?)
            }
            _ => Err(Misfit::Field(name).into()),
        }
    }
}

/// A color as `RRGGBB`.
struct Color([u8; 3]);

impl Form for Color {
    fn read<P: Places>(
        value: &Value,
        name: &'static str,
        places: &mut P,
    ) -> Result<Self, P::Error> {
        let digits = text(value, name)?;
        let plain = digits.len() == 6 && digits.bytes().all(|b| b.is_ascii_hexdigit());
        let number = plain.then(|| u32::from_str_radix(digits, 16).ok());
        let number = number.flatten();
        if number.is_none() {
            places.refuse(Misfit::Format)?;
        }
        let [_, red, green, blue] = number.unwrap_or_default().to_be_bytes();
        Ok(Self([red, green, blue]))
    }
}

/// A font size in points, kept in hundredths.
struct Points(NonZeroU32);

impl Form for Points {
    fn read<P: Places>(
        value: &Value,
        name: &'static str,
        places: &mut P,
    ) -> Result<Self, P::Error> {
        let points = match value {
            Value::Whole(number) => *number as f64,
            Value::Number(number) => *number,
            _ => return Err(Misfit::Field(name).into()),
        };
        let hundredths = (points * 100.).round();
        let size = (1.0..=f64::from(u32::MAX))
            .contains(&hundredths)
            .then(|| NonZeroU32::new(hundredths as u32))
            .flatten();
        if size.is_none() {
            places.refuse(Misfit::Format)?;
        }
        Ok(Self(size.unwrap_or(NonZeroU32::MIN)))
    }
}

impl Form for Format {
    fn read<P: Places>(
        value: &Value,
        name: &'static str,
        places: &mut P,
    ) -> Result<Self, P::Error> {
        let mut fields = Fields::of(value, name)?;
        let color = |color: Option<Color>| color.map(|Color(rgb)| rgb);
        let size: Option<Points> = fields.take("size_pt", places)?;
        let format = Self {
            spacing: fields.take("spacing", places)?,
            width_percent: fields.take("width_percent", places)?,
            position: fields.take("position", places)?,
            kern: fields.take("kern", places)?,
            snap_to_grid: fields.take("snap_to_grid", places)?,
            bold: fields.take("bold", places)?,
            italic: fields.take("italic", places)?,
            hidden: fields.take("hidden", places)?,
            language: fields.take("language", places)?,
            font_family: fields.take("font", places)?,
            font_size_hundredths_pt: size.map(|Points(size)| size),
            color_rgb: color(fields.take("color", places)?),
            script: fields.take("script", places)?,
            highlight_rgb: color(fields.take("highlight", places)?),
            underline: fields.take("underline", places)?,
            underline_rgb: color(fields.take("underline_color", places)?),
            strike: fields.take("strike", places)?,
            caps: fields.take("caps", places)?,
            small_caps: fields.take("small_caps", places)?,
            emphasis: fields.take("emphasis", places)?,
            ligatures: fields.take("ligatures", places)?,
            rtl: fields.take("rtl", places)?,
            baseline: fields.take("baseline", places)?,
            alt_language: fields.take("alt_language", places)?,
        };
        fields.end()?;
        Ok(format)
    }
}

impl Form for CellValue {
    fn read<P: Places>(value: &Value, name: &'static str, _: &mut P) -> Result<Self, P::Error> {
        Ok(match value {
            Value::Nothing => Self::Blank,
            Value::Boolean(value) => Self::Boolean(*value),
            Value::Whole(number) => Self::Number(*number as f64),
            Value::Number(number) => Self::Number(*number),
            Value::Text(text) => Self::Text(text.clone()),
            Value::Record(_) => {
                let mut fields = Fields::of(value, name)?;
                let value = if let Some(error) = fields.find("error") {
                    Self::Error(text(error, "error")?.to_owned())
                } else {
                    Self::Formula(text(fields.need("formula")?, "formula")?.to_owned())
                };
                fields.end()?;
                value
            }
            Value::Bytes(_) | Value::Secret(_) | Value::List(_) => {
                return Err(Misfit::Field(name).into());
            }
        })
    }
}

impl Form for CellRange {
    fn read<P: Places>(
        value: &Value,
        name: &'static str,
        places: &mut P,
    ) -> Result<Self, P::Error> {
        let mut fields = Fields::of(value, name)?;
        let range = fields.area(places)?;
        fields.end()?;
        Ok(range)
    }
}

impl Form for CellAddress {
    fn read<P: Places>(
        value: &Value,
        name: &'static str,
        places: &mut P,
    ) -> Result<Self, P::Error> {
        let mut fields = Fields::of(value, name)?;
        let cell = fields.cell(places)?;
        fields.end()?;
        Ok(cell)
    }
}

impl Form for Step {
    fn read<P: Places>(
        value: &Value,
        name: &'static str,
        places: &mut P,
    ) -> Result<Self, P::Error> {
        let mut fields = Fields::of(value, name)?;
        let at = single(ObjectId::from_value(0), fields.need("cell")?, places)?;
        let block = fields.take("block", places)?;
        fields.end()?;
        Ok(Self {
            row: at.row,
            column: at.column,
            block,
        })
    }
}

impl Form for CommentTarget {
    fn read<P: Places>(
        value: &Value,
        name: &'static str,
        places: &mut P,
    ) -> Result<Self, P::Error> {
        let mut fields = Fields::of(value, name)?;
        if fields.has("slide") {
            let target = Self::Slide {
                slide: fields.take("slide", places)?,
                x_emu: fields.take("x_emu", places)?,
                y_emu: fields.take("y_emu", places)?,
            };
            fields.end()?;
            return Ok(target);
        }
        if fields.has("cell") && fields.has("bytes") {
            return Err(Misfit::Extra.into());
        }
        Ok(match fields.text(places, TextUse::Keep)? {
            (EditTarget::Object(paragraph), bytes) => Self::Text { paragraph, bytes },
            (EditTarget::Cell(cell), _) => Self::Cell(cell),
        })
    }
}

impl Form for Crop {
    fn read<P: Places>(
        value: &Value,
        name: &'static str,
        places: &mut P,
    ) -> Result<Self, P::Error> {
        let mut fields = Fields::of(value, name)?;
        let [left, top, right, bottom] = [
            fields.take("left", places)?,
            fields.take("top", places)?,
            fields.take("right", places)?,
            fields.take("bottom", places)?,
        ];
        fields.end()?;
        Ok(Self::new(left, top, right, bottom).map_err(|_| Misfit::Field(name))?)
    }
}

impl Form for Figure {
    fn read<P: Places>(
        value: &Value,
        name: &'static str,
        places: &mut P,
    ) -> Result<Self, P::Error> {
        let mut fields = Fields::of(value, name)?;
        let figure = match text(fields.need("kind")?, "kind")? {
            "rectangle" => Self::Rectangle,
            "ellipse" => Self::Ellipse,
            "path" => Self::Path(VectorPath {
                segments: fields.take("segments", places)?,
                even_odd: fields.take("even_odd", places)?,
            }),
            "text_box" => Self::TextBox(fields.take("text", places)?),
            "picture" => {
                let Bytes(bytes) = fields.take("data", places)?;
                let crop: Option<Crop> = fields.take("crop", places)?;
                Self::Picture {
                    bytes,
                    crop: crop.unwrap_or_default(),
                    alt_text: fields.take("alt_text", places)?,
                }
            }
            _ => return Err(Misfit::Field("kind").into()),
        };
        fields.end()?;
        Ok(figure)
    }
}

records! {
    ParagraphFormat { heading_level, alignment }
    Ligatures { standard, contextual, historical, discretional }
    SlideRect { left_emu, top_emu, width_emu, height_emu }
    SlideSize { width_emu, height_emu }
    SlideSection { name, first }
    CustomShow { name, slides }
    SlideTransition { effect, duration_ms, speed, advance_click, advance_after_ms }
    SortKey { column, descending }
}

choices! {
    Alignment {
        "start" => Start, "center" => Center, "end" => End, "justify" => Justify,
        "distribute" => Distribute
    }
    Script { "baseline" => Baseline, "subscript" => Subscript, "superscript" => Superscript }
    Strike { "none" => None, "single" => Single, "double" => Double }
    Emphasis {
        "none" => None, "dot" => Dot, "comma" => Comma, "circle" => Circle, "under_dot" => UnderDot
    }
    Underline {
        "none" => None, "single" => Single, "double" => Double, "words" => Words,
        "heavy" => Heavy, "dotted" => Dotted, "dotted_heavy" => DottedHeavy, "dash" => Dash,
        "dash_heavy" => DashHeavy, "dash_long" => DashLong, "dash_long_heavy" => DashLongHeavy,
        "dot_dash" => DotDash, "dot_dash_heavy" => DotDashHeavy, "dot_dot_dash" => DotDotDash,
        "dot_dot_dash_heavy" => DotDotDashHeavy, "wavy" => Wavy, "wavy_heavy" => WavyHeavy,
        "wavy_double" => WavyDouble, "accounting" => Accounting,
        "double_accounting" => DoubleAccounting
    }
    SheetVisibility { "visible" => Visible, "hidden" => Hidden, "very_hidden" => VeryHidden }
    Axis { "rows" => Rows, "columns" => Columns }
    Resize { "insert" => Insert, "delete" => Delete }
    SlideResize { "fit" => Fit, "fill" => Fill }
    SlideAlign {
        "left" => Left, "center" => Center, "right" => Right, "top" => Top, "middle" => Middle,
        "bottom" => Bottom
    }
    AlignTo { "selection" => Selection, "slide" => Slide, "first" => First }
    SlideAxis { "horizontal" => Horizontal, "vertical" => Vertical }
    MatchSize { "width" => Width, "height" => Height, "both" => Both }
    LayerOrder {
        "back" => Back, "backward" => Backward, "forward" => Forward, "front" => Front
    }
    Segment {
        "move" => Move { 0: to },
        "line" => Line { 0: to },
        "quadratic" => Quadratic { 0: control, 1: to },
        "cubic" => Cubic { 0: first, 1: second, 2: to },
        "close" => Close
    }
    ShowKind {
        "presenter" => Presenter,
        "window" => Window { scrollbar: scrollbar },
        "kiosk" => Kiosk { restart_ms: restart_ms }
    }
    ShowPages {
        "all" => All,
        "range" => Range { first: first, last: last },
        "custom" => Custom { 0: name }
    }
    ShowAction {
        "next" => Next, "previous" => Previous, "first" => First, "last" => Last,
        "last_viewed" => LastViewed, "end" => End,
        "custom" => Custom { name: name, returns: returns }
    }
    MorphMode { "object" => Object, "word" => Word, "character" => Character }
    PageMove { "push" => Push, "cover" => Cover, "uncover" => Uncover }
    AnimationDirection {
        "left" => Left, "right" => Right, "up" => Up, "down" => Down, "up_left" => UpLeft,
        "up_right" => UpRight, "down_left" => DownLeft, "down_right" => DownRight
    }
    RevealPattern {
        "wipe" => Wipe { 0: edge },
        "barn" => Barn { vertical: vertical, out: out },
        "blinds" => Blinds { vertical: vertical },
        "box" => Box { out: out },
        "checkerboard" => Checkerboard { down: down },
        "circle" => Circle { out: out },
        "diamond" => Diamond { out: out },
        "dissolve" => Dissolve,
        "plus" => Plus { out: out },
        "random_bars" => RandomBars { vertical: vertical },
        "strips" => Strips { 0: corner },
        "wedge" => Wedge,
        "wheel" => Wheel { spokes: spokes }
    }
    TransitionSpeed { "slow" => Slow, "medium" => Medium, "fast" => Fast }
    TransitionEffect {
        "none" => None, "fade_smoothly" => FadeSmoothly,
        "fade_through_black" => FadeThroughBlack, "push_left" => PushLeft, "push_up" => PushUp,
        "cover_left" => CoverLeft, "uncover_left" => UncoverLeft, "wipe_right" => WipeRight,
        "split_vertical_out" => SplitVerticalOut, "dissolve" => Dissolve,
        "morph" => Morph { 0: mode },
        "move" => Move { 0: page, 1: direction },
        "reveal" => Reveal { 0: pattern },
        "cut_through_black" => CutThroughBlack
    }
}

/// A new variant does not compile before it has a name.
macro_rules! names {
    ($($variant:ident => $name:literal),+ $(,)?) => {
        /// The name of every operation.
        pub const NAMES: &[&str] = &[$($name),+];

        impl Operation {
            pub fn name(&self) -> &'static str {
                match self {
                    $(Self::$variant { .. } => $name),+
                }
            }
        }
    };
}

names! {
    ReplaceText => "replace_text",
    FormatText => "format_text",
    InsertParagraph => "insert_paragraph",
    InsertParagraphAfter => "insert_paragraph_after",
    RemoveObject => "remove_object",
    SetCell => "set_cell",
    SetRange => "set_range",
    SetNumberFormat => "set_number_format",
    AddSheet => "add_sheet",
    RenameSheet => "rename_sheet",
    MoveSheet => "move_sheet",
    SetNotes => "set_notes",
    HideSlide => "hide_slide",
    MoveSlide => "move_slide",
    RemoveSlide => "remove_slide",
    Duplicate => "duplicate",
    MoveObject => "move_object",
    SetParagraphFormat => "set_paragraph_format",
    SetStyle => "set_style",
    InsertStyle => "insert_style",
    UpdateStyle => "update_style",
    RemoveStyle => "remove_style",
    InsertTable => "insert_table",
    InsertDrawing => "insert_drawing",
    InsertComment => "insert_comment",
    InsertThread => "insert_thread",
    ReplyToComment => "reply_to_comment",
    ResolveComment => "resolve_comment",
    EditComment => "edit_comment",
    EditNote => "edit_note",
    ShowNote => "show_note",
    RemoveComment => "remove_comment",
    CopySheet => "copy_sheet",
    SetSheetVisibility => "set_sheet_visibility",
    ProtectSheet => "protect_sheet",
    ProtectPart => "protect_part",
    ProtectStructure => "protect_structure",
    DefineName => "define_name",
    RemoveDefinedName => "remove_defined_name",
    MergeCells => "merge_cells",
    SplitCells => "split_cells",
    FillCells => "fill_cells",
    ResizeSheet => "resize_sheet",
    SetArrayFormula => "set_array_formula",
    ClearArrayFormula => "clear_array_formula",
    CopyRange => "copy_range",
    MoveRange => "move_range",
    InsertCut => "insert_cut",
    SortRows => "sort_rows",
    InsertSlide => "insert_slide",
    DuplicateSlide => "duplicate_slide",
    SetSlideSize => "set_slide_size",
    ResizeSlides => "resize_slides",
    SetSlideLink => "set_slide_link",
    SetSections => "set_sections",
    SetCustomShows => "set_custom_shows",
    SetSlideSetup => "set_slide_setup",
    SetShowSetup => "set_show_setup",
    SetShowAction => "set_show_action",
    SetTransition => "set_transition",
    SetAllTransitions => "set_all_transitions",
    SetSlideFrame => "set_slide_frame",
    MoveObjects => "move_objects",
    AlignObjects => "align_objects",
    DistributeObjects => "distribute_objects",
    MatchObjectSize => "match_object_size",
    RotateObjects => "rotate_objects",
    CropObjects => "crop_objects",
    OrderObjects => "order_objects",
    GroupObjects => "group_objects",
    SplitGroups => "split_groups",
    ConnectObjects => "connect_objects",
}

/// The operation of this name with these fields.
pub fn read<P: Places>(
    name: &str,
    fields: &[(String, Value)],
    places: &mut P,
) -> Result<Operation, P::Error> {
    let mut fields = Fields::new(fields);
    let operation = operation(name, &mut fields, places)?;
    fields.end()?;
    Ok(operation)
}

fn operation<P: Places>(
    name: &str,
    fields: &mut Fields<'_>,
    places: &mut P,
) -> Result<Operation, P::Error> {
    macro_rules! take {
        ($name:literal) => {
            fields.take($name, places)?
        };
    }
    Ok(match name {
        "replace_text" => {
            let from = match fields.find("from") {
                None | Some(Value::Nothing) => None,
                Some(value) => Some(text(value, "from")?),
            };
            let to = text(fields.need("to")?, "to")?;
            let target = Fields::of(fields.need("target")?, "target")?;
            let (target, bytes) = target.text(places, TextUse::Replace { from, to })?;
            Operation::ReplaceText {
                target,
                bytes,
                text: to.to_owned(),
            }
        }
        "format_text" => {
            let format: Format = take!("format");
            let target = Fields::of(fields.need("target")?, "target")?;
            let (target, bytes) = target.text(places, TextUse::Keep)?;
            if matches!(target, EditTarget::Cell(_)) {
                places.refuse(Misfit::CellFormat)?;
            }
            if format == Format::default() {
                places.refuse(Misfit::Format)?;
            }
            Operation::FormatText {
                object: target.object(),
                bytes,
                format,
            }
        }
        "insert_paragraph" => Operation::InsertParagraph {
            before: fields.some_object("before", places)?,
            text: take!("text"),
        },
        "insert_paragraph_after" => Operation::InsertParagraphAfter {
            after: fields.object("after", places)?,
            text: take!("text"),
        },
        "remove_object" => Operation::RemoveObject(fields.object("object", places)?),
        "duplicate" => Operation::Duplicate(fields.object("object", places)?),
        "protect_part" => Operation::ProtectPart {
            object: fields.object("object", places)?,
            protect: take!("protect"),
            key: fields.key(places)?,
        },
        "move_object" => Operation::MoveObject {
            object: fields.object("object", places)?,
            to: take!("to"),
        },
        "set_paragraph_format" => Operation::SetParagraphFormat {
            object: fields.object("object", places)?,
            format: take!("format"),
        },
        "set_style" => Operation::SetStyle {
            object: fields.object("object", places)?,
            style: take!("style"),
        },
        "insert_style" => Operation::InsertStyle(fields.style(places)?),
        "update_style" => Operation::UpdateStyle {
            id: take!("style"),
            style: fields.style(places)?,
        },
        "remove_style" => Operation::RemoveStyle(take!("style")),
        "insert_table" => Operation::InsertTable {
            before: fields.some_object("before", places)?,
            rows: take!("rows"),
            columns: take!("columns"),
        },
        "insert_drawing" => Operation::InsertDrawing {
            slide: take!("slide"),
            frame: take!("frame"),
            figure: take!("figure"),
        },
        "insert_comment" => Operation::InsertComment(fields.comment(places)?),
        "insert_thread" => Operation::InsertThread(fields.comment(places)?),
        "reply_to_comment" => Operation::ReplyToComment {
            id: take!("comment"),
            reply: CommentReply {
                author: take!("author"),
                created_unix_ms: take!("created_unix_ms"),
                text: take!("text"),
                parent: take!("parent"),
            },
        },
        "resolve_comment" => Operation::ResolveComment {
            id: take!("comment"),
            resolved: take!("resolved"),
        },
        "edit_comment" => Operation::EditComment {
            id: take!("comment"),
            text: take!("text"),
        },
        "edit_note" => Operation::EditNote {
            id: take!("comment"),
            text: take!("text"),
        },
        "show_note" => Operation::ShowNote {
            id: take!("comment"),
            visible: take!("visible"),
        },
        "remove_comment" => Operation::RemoveComment(take!("comment")),
        _ => return sheet_operation(name, fields, places),
    })
}

fn sheet_operation<P: Places>(
    name: &str,
    fields: &mut Fields<'_>,
    places: &mut P,
) -> Result<Operation, P::Error> {
    macro_rules! take {
        ($name:literal) => {
            fields.take($name, places)?
        };
    }
    Ok(match name {
        "set_cell" => Operation::SetCell {
            cell: fields.cell(places)?,
            value: take!("value"),
        },
        "set_range" => {
            let range = fields.area(places)?;
            let rows: Vec<Vec<CellValue>> = take!("values");
            let (height, width) = (range.row_count, range.column_count);
            if rows.len() != height as usize || rows.iter().any(|row| row.len() != width as usize) {
                places.refuse(Misfit::RangeSize {
                    rows: height,
                    columns: width,
                })?;
            }
            Operation::SetRange {
                range,
                values: rows.into_iter().flatten().collect(),
            }
        }
        "set_number_format" => Operation::SetNumberFormat {
            range: fields.area(places)?,
            code: take!("code"),
        },
        "add_sheet" => Operation::AddSheet {
            name: take!("name"),
        },
        "rename_sheet" => Operation::RenameSheet {
            sheet: fields.sheet(places)?,
            name: take!("name"),
        },
        "move_sheet" => Operation::MoveSheet {
            sheet: fields.sheet(places)?,
            to: fields.position("to", places)?,
        },
        "copy_sheet" => Operation::CopySheet {
            sheet: fields.sheet(places)?,
            name: take!("name"),
        },
        "set_sheet_visibility" => Operation::SetSheetVisibility {
            sheet: fields.sheet(places)?,
            visibility: take!("visibility"),
        },
        "protect_sheet" => Operation::ProtectSheet {
            sheet: fields.sheet(places)?,
            protect: take!("protect"),
            key: fields.key(places)?,
        },
        "protect_structure" => Operation::ProtectStructure {
            protect: take!("protect"),
            key: fields.key(places)?,
        },
        "define_name" => Operation::DefineName {
            sheet: fields.some_sheet(places)?,
            name: take!("name"),
            source: take!("source"),
        },
        "remove_defined_name" => Operation::RemoveDefinedName {
            sheet: fields.some_sheet(places)?,
            name: take!("name"),
        },
        "merge_cells" => Operation::MergeCells(fields.area(places)?),
        "split_cells" => Operation::SplitCells(fields.cell(places)?),
        "fill_cells" => Operation::FillCells {
            source: take!("source"),
            destination: take!("destination"),
        },
        "resize_sheet" => Operation::ResizeSheet {
            sheet: fields.table(places)?,
            axis: take!("axis"),
            at: take!("at"),
            count: take!("count"),
            change: take!("change"),
        },
        "set_array_formula" => Operation::SetArrayFormula {
            range: fields.area(places)?,
            formula: take!("formula"),
        },
        "clear_array_formula" => Operation::ClearArrayFormula(fields.area(places)?),
        "copy_range" => Operation::CopyRange {
            source: take!("source"),
            to: take!("to"),
        },
        "move_range" => Operation::MoveRange {
            source: take!("source"),
            to: take!("to"),
        },
        "insert_cut" => Operation::InsertCut {
            source: take!("source"),
            before: take!("before"),
            axis: take!("axis"),
        },
        "sort_rows" => Operation::SortRows {
            range: fields.area(places)?,
            keys: take!("keys"),
        },
        _ => return slide_operation(name, fields, places),
    })
}

fn slide_operation<P: Places>(
    name: &str,
    fields: &mut Fields<'_>,
    places: &mut P,
) -> Result<Operation, P::Error> {
    macro_rules! take {
        ($name:literal) => {
            fields.take($name, places)?
        };
    }
    Ok(match name {
        "set_notes" => Operation::SetNotes {
            slide: take!("slide"),
            text: take!("text"),
        },
        "hide_slide" => Operation::HideSlide {
            slide: take!("slide"),
            hidden: take!("hidden"),
        },
        "move_slide" => Operation::MoveSlide {
            slide: take!("slide"),
            to: fields.position("to", places)?,
        },
        "remove_slide" => Operation::RemoveSlide(take!("slide")),
        "insert_slide" => Operation::InsertSlide {
            at: fields.position("at", places)?,
        },
        "duplicate_slide" => Operation::DuplicateSlide(take!("slide")),
        "set_slide_size" => Operation::SetSlideSize(take!("size")),
        "resize_slides" => Operation::ResizeSlides {
            size: take!("size"),
            how: take!("how"),
        },
        "set_slide_link" => Operation::SetSlideLink {
            object: take!("object"),
            target: take!("slide"),
        },
        "set_sections" => Operation::SetSections(take!("sections")),
        "set_custom_shows" => Operation::SetCustomShows(take!("shows")),
        "set_slide_setup" => Operation::SetSlideSetup(SlideSetup {
            first_number: take!("first_number"),
            notes_size: take!("notes_size"),
        }),
        "set_show_setup" => Operation::SetShowSetup(ShowSetup {
            kind: take!("kind"),
            pages: take!("pages"),
            repeat: take!("repeat"),
            pause_ms: take!("pause_ms"),
            timings: take!("timings"),
            animations: take!("animations"),
            narration: take!("narration"),
        }),
        "set_show_action" => Operation::SetShowAction {
            object: take!("object"),
            action: take!("action"),
        },
        "set_transition" => Operation::SetTransition {
            slide: take!("slide"),
            transition: take!("transition"),
        },
        "set_all_transitions" => Operation::SetAllTransitions(take!("transition")),
        "set_slide_frame" => Operation::SetSlideFrame {
            object: take!("object"),
            frame: take!("frame"),
        },
        "move_objects" => Operation::MoveObjects {
            selected: fields.selected(places)?,
            by_emu: take!("by_emu"),
        },
        "align_objects" => Operation::AlignObjects {
            selected: fields.selected(places)?,
            align: take!("align"),
            to: take!("to"),
        },
        "distribute_objects" => Operation::DistributeObjects {
            selected: fields.selected(places)?,
            axis: take!("axis"),
        },
        "match_object_size" => Operation::MatchObjectSize {
            selected: fields.selected(places)?,
            size: take!("size"),
        },
        "rotate_objects" => Operation::RotateObjects {
            selected: fields.selected(places)?,
            angle: take!("angle"),
            center_emu: take!("center_emu"),
        },
        "crop_objects" => Operation::CropObjects {
            selected: fields.selected(places)?,
            crop: take!("crop"),
        },
        "order_objects" => Operation::OrderObjects {
            selected: fields.selected(places)?,
            order: take!("order"),
        },
        "group_objects" => Operation::GroupObjects(fields.selected(places)?),
        "split_groups" => Operation::SplitGroups(fields.selected(places)?),
        "connect_objects" => Operation::ConnectObjects {
            start: take!("start"),
            end: take!("end"),
        },
        _ => return Err(Misfit::Name.into()),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Takes every place as it is given and refuses what does not fit.
    struct Given;

    impl Places for Given {
        type Error = Misfit;

        fn object(&mut self, number: u64, path: &[Step]) -> Result<ObjectId, Misfit> {
            Anywhere.object(number, path)
        }

        fn sheet(&mut self, sheet: Sheet<'_>) -> Result<ObjectId, Misfit> {
            Anywhere.sheet(sheet)
        }

        fn slide(&mut self, number: u64) -> Result<SlideId, Misfit> {
            Anywhere.slide(number)
        }

        fn style(&mut self, number: u64) -> Result<StyleId, Misfit> {
            Anywhere.style(number)
        }

        fn comment(&mut self, number: u64) -> Result<CommentId, Misfit> {
            Anywhere.comment(number)
        }

        fn text(
            &mut self,
            place: TextPlace<'_>,
            purpose: TextUse<'_>,
        ) -> Result<(EditTarget, Range<usize>), Misfit> {
            Anywhere.text(place, purpose)
        }
    }

    fn record(fields: &[(&str, Value)]) -> Vec<(String, Value)> {
        let own = |(name, value): &(&str, Value)| ((*name).to_owned(), value.clone());
        fields.iter().map(own).collect()
    }

    fn word(text: &str) -> Value {
        Value::Text(text.into())
    }

    fn numbers(list: &[i128]) -> Value {
        Value::List(list.iter().copied().map(Value::Whole).collect())
    }

    #[test]
    fn a_key_is_taken_as_a_secret_alone_and_never_printed() {
        let key = || Credential::new(b"Test-only".to_vec());
        for name in ["protect_sheet", "protect_structure", "protect_part"] {
            let with = |key: Value| {
                let mut fields = vec![("protect", Value::Boolean(true)), ("key", key)];
                match name {
                    "protect_sheet" => fields.push(("sheet", Value::Whole(1))),
                    "protect_part" => fields.push(("object", Value::Whole(1))),
                    _ => {}
                }
                record(&fields)
            };
            let fields = with(Value::Secret(key()));
            let (Operation::ProtectSheet { key: found, .. }
            | Operation::ProtectStructure { key: found, .. }
            | Operation::ProtectPart { key: found, .. }) = read(name, &fields, &mut Given).unwrap()
            else {
                panic!("{name}");
            };
            assert_eq!(found, Some(key()));
            assert!(!format!("{fields:?} {found:?}").contains("Test-only"));
            for plain in [word("Test-only"), Value::Bytes(b"Test-only".to_vec())] {
                assert_eq!(check(name, &with(plain)), Err(Misfit::Field("key")));
            }
        }
    }

    #[test]
    fn every_name_is_read_and_needs_its_fields() {
        for name in NAMES {
            let found = check(name, &[]);
            assert!(matches!(found, Err(Misfit::Field(_))), "{name} {found:?}");
        }
        assert_eq!(check("erase", &[]), Err(Misfit::Name));
        let names: std::collections::BTreeSet<_> = NAMES.iter().collect();
        assert_eq!(names.len(), NAMES.len());
    }

    #[test]
    fn a_field_is_taken_once_and_none_is_left() {
        let name = ("name", word("S"));
        let good = record(std::slice::from_ref(&name));
        let found = read("add_sheet", &good, &mut Given).unwrap();
        assert_eq!(
            (found.name(), check("add_sheet", &good)),
            ("add_sheet", Ok(()))
        );
        for bad in [
            record(&[name.clone(), name.clone()]),
            record(&[name.clone(), ("mode", Value::Whole(1))]),
        ] {
            assert_eq!(check("add_sheet", &bad), Err(Misfit::Extra));
        }
        let other = record(&[("name", Value::Whole(1))]);
        assert_eq!(check("add_sheet", &other), Err(Misfit::Field("name")));
    }

    #[test]
    fn cells_have_names_or_numbers() {
        let at = |place: Value| {
            let fields = record(&[("sheet", word("S")), ("cell", place), ("value", word("x"))]);
            match read("set_cell", &fields, &mut Given)? {
                Operation::SetCell { cell, .. } => Ok((cell.row, cell.column)),
                other => panic!("{other:?}"),
            }
        };
        assert_eq!(at(word("C2")), Ok((1, 2)));
        assert_eq!(at(numbers(&[1, 2])), Ok((1, 2)));
        for bad in [word("C2:C3"), word("ZZZZ1"), word("T!A1"), numbers(&[1])] {
            assert_eq!(at(bad), Err(Misfit::Range));
        }
        assert_eq!(at(numbers(&[-1, 2])), Err(Misfit::Field("cell")));
        let table = ObjectId::from_value(0);
        let rows = cells(table, "3:4").unwrap();
        assert_eq!((rows.first_row, rows.row_count), (2, 2));
        let given = area(table, &numbers(&[2, 0, 2, 1]), &mut Given).unwrap();
        assert_eq!(
            (given.first_row, given.row_count, given.column_count),
            (2, 2, 1)
        );
    }

    #[test]
    fn a_range_takes_as_many_values_as_it_has_cells() {
        let fields = |rows: &[usize]| {
            let row = |cells: &usize| Value::List(vec![Value::Nothing; *cells]);
            let values = Value::List(rows.iter().map(row).collect());
            record(&[
                ("sheet", word("S")),
                ("range", word("A1:B2")),
                ("values", values),
            ])
        };
        let size = Misfit::RangeSize {
            rows: 2,
            columns: 2,
        };
        assert!(read("set_range", &fields(&[2, 2]), &mut Given).is_ok());
        for bad in [&[2][..], &[2, 1], &[4], &[3, 1]] {
            assert_eq!(read("set_range", &fields(bad), &mut Given), Err(size));
            // The fields themselves are in order.
            assert_eq!(check("set_range", &fields(bad)), Ok(()));
        }
    }

    #[test]
    fn cell_values_keep_their_type() {
        let formula = Value::Record(record(&[("formula", word("=A1"))]));
        let error = Value::Record(record(&[("error", word("#N/A"))]));
        for (value, expected) in [
            (Value::Nothing, CellValue::Blank),
            (Value::Boolean(true), CellValue::Boolean(true)),
            (Value::Whole(2), CellValue::Number(2.)),
            (Value::Number(2.5), CellValue::Number(2.5)),
            (word("2"), CellValue::Text("2".into())),
            (formula, CellValue::Formula("=A1".into())),
            (error, CellValue::Error("#N/A".into())),
        ] {
            assert_eq!(CellValue::read(&value, "value", &mut Given), Ok(expected));
        }
    }

    #[test]
    fn a_wrong_field_is_found_behind_a_wrong_value() {
        let fields = record(&[("slide", Value::Whole(1)), ("to", Value::Whole(0))]);
        assert_eq!(check("move_slide", &fields), Ok(()));
        let found = read("move_slide", &fields, &mut Given);
        assert_eq!(found, Err(Misfit::Position));
        let more = [fields, record(&[("new", Value::Whole(1))])].concat();
        assert_eq!(check("move_slide", &more), Err(Misfit::Extra));
    }

    #[test]
    fn formats_take_points_and_colors() {
        let format = |fields: &[(&str, Value)]| {
            let target = record(&[("object", Value::Whole(4)), ("bytes", numbers(&[0, 2]))]);
            let fields = record(&[
                ("target", Value::Record(target)),
                ("format", Value::Record(record(fields))),
            ]);
            match read("format_text", &fields, &mut Given)? {
                Operation::FormatText { format, .. } => Ok(format),
                other => panic!("{other:?}"),
            }
        };
        let found = format(&[("size_pt", Value::Number(10.5)), ("color", word("0a10FF"))]);
        let found = found.unwrap();
        assert_eq!(found.font_size_hundredths_pt, NonZeroU32::new(1050));
        assert_eq!(found.color_rgb, Some([10, 16, 255]));
        for bad in [
            ("size_pt", Value::Whole(0)),
            ("size_pt", Value::Number(f64::NAN)),
            ("color", word("+12345")),
            ("color", word("fff")),
            ("bold", Value::Nothing),
        ] {
            assert_eq!(
                format(std::slice::from_ref(&bad)),
                Err(Misfit::Format),
                "{bad:?}"
            );
        }
        assert_eq!(format(&[("bold", word("yes"))]), Err(Misfit::Field("bold")));
    }
}
