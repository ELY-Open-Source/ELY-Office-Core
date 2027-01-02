use crate::{
    BoundSnapshot,
    model::{Object, ObjectId, TextFormat},
    render::{RenderError, math, styled_ranges},
    text::{Fonts, TextStyle},
};

impl BoundSnapshot {
    /// Resolve an inline equation and its inherited font on this snapshot.
    pub fn layout_equation(
        &self,
        id: ObjectId,
        fonts: &mut Fonts,
        style: &TextStyle,
    ) -> Result<math::MathLayout, RenderError> {
        let model = self.snapshot().model();
        let Object::Equation(equation) = model.object(id)? else {
            return Err(RenderError::UnsupportedObject(id));
        };
        let inherited = model
            .object_style(id)?
            .map(|key| model.resolve_style(key))
            .transpose()?
            .and_then(|format| {
                styled_ranges(
                    style,
                    vec![TextFormat {
                        bytes: 0..1,
                        format,
                    }],
                )
                .pop()
            });
        let layout = if model.equation_stands_alone(id)? {
            math::display
        } else {
            math::layout
        };
        layout(
            equation,
            fonts,
            inherited.as_ref().map_or(style, |r| &r.style),
        )
    }
}
