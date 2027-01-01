mod accessibility_lint;
mod color_literals;
pub use accessibility_lint::{
    ACCESSIBILITY_ROLES, AccessibilityLint, component_accessibility_lints,
    invalid_accessibility_value,
};
pub use color_literals::{ComponentColorLiteral, component_color_literals};
pub mod parser;
mod parts;
pub mod style;
mod token_usage;
pub use parts::style_parts;
pub use token_usage::{ThemeTokenRead, unknown_theme_token_reads};
/// Single-file component parser for `.mesh` files.
///
/// A `.mesh` file contains these blocks:
///
/// ```text
/// <template>  — XHTML-like markup
/// <script lang="luau"> — Luau logic
/// <style>     — CSS-like styling with theme token references
/// ```
///
/// This crate parses these blocks into a typed AST. It has no runtime
/// execution dependencies. CSS values and keyframe syntax come from the
/// renderer-neutral shared styling layer in `mesh-core-theme`.
pub mod template;

pub use parser::{
    ParseError, parse_component, parse_component_shared, parse_inline_style, parse_luau_script,
    parse_prop_declarations, referenced_identifiers,
};
pub use style::*;
pub use template::*;

use lightningcss::{
    properties::size::Size,
    traits::Parse,
    values::{
        angle::Angle,
        color::CssColor,
        ident::{CustomIdent, DashedIdent},
        length::LengthValue,
        percentage::Percentage,
        resolution::Resolution,
        time::Time,
    },
};

pub use mesh_core_expression::{
    CompiledExpression, ExpressionCompileError, SharedCompiledExpression, compile_expression,
};

/// A parsed authoring-time import from a `.mesh` script block.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ComponentImport {
    pub alias: String,
    pub target: ComponentImportTarget,
    /// The complete import statement in the owning script block.
    pub span: SourceSpan,
    /// The imported local name.
    pub alias_span: SourceSpan,
    /// The quoted import target, including its quotes when authored that way.
    pub target_span: SourceSpan,
}

/// Supported explicit import targets.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ComponentImportTarget {
    /// A local component file, either relative to the importing file or `@src/...`.
    ComponentLocal(String),
    /// A frontend module ID, such as `@mesh/volume-bar`.
    ComponentModule(String),
    /// A path below a module, such as `@mesh/audio/mixer`, bound to a name
    /// that can be a component tag. The parser cannot see manifests: the
    /// path is a named component export when the module declares one, and a
    /// Luau library file otherwise.
    ModulePath { module: String, path: String },
    /// A MESH interface API, such as `mesh.audio` with an optional version requirement.
    InterfaceApi {
        interface: String,
        version: Option<String>,
    },
}

/// A parsed `.mesh` single-file component.
#[derive(Debug, Clone)]
pub struct ComponentFile {
    /// The validated top-level block sequence, in source order.
    ///
    /// The parsed block ASTs below intentionally remain specialized, but this
    /// metadata keeps their source ownership and ordering available to
    /// compiler/tooling consumers without re-scanning the source text.
    pub blocks: Vec<ComponentBlock>,
    pub imports: Vec<ComponentImport>,
    pub props: Option<PropsBlock>,
    pub template: Option<TemplateBlock>,
    pub script: Option<ScriptBlock>,
    pub style: Option<StyleBlock>,
    /// Every template expression, deduplicated and compiled once while the
    /// component is parsed. Renderers and the Luau runtime share these values.
    pub template_expressions: Vec<SharedCompiledExpression>,
    /// Where each of `template_expressions` first appears, by index; `None`
    /// for an expression whose attribute carries no span.
    pub template_expression_positions: Vec<Option<SourcePosition>>,
}

/// A 1-based line and column (counted in characters) in a `.mesh` source.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SourcePosition {
    pub line: usize,
    pub column: usize,
}

impl SourcePosition {
    /// The position of byte `offset` in `source`, clamped to its length.
    pub fn at(source: &str, offset: usize) -> Self {
        let mut offset = offset.min(source.len());
        while !source.is_char_boundary(offset) {
            offset -= 1;
        }
        let before = &source[..offset];
        let line_start = before.rfind('\n').map_or(0, |newline| newline + 1);
        Self {
            line: before.matches('\n').count() + 1,
            column: before[line_start..].chars().count() + 1,
        }
    }
}

/// A half-open byte range into the original `.mesh` source.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct SourceSpan {
    pub start: usize,
    pub end: usize,
}

/// The typed source category assigned to parser diagnostics.
///
/// This deliberately lives beside the AST rather than in the runtime
/// diagnostics crate: component parsing is a low-level authoring operation and
/// must remain usable by compiler and tooling consumers without runtime
/// dependencies.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ParseDiagnosticCategory {
    Syntax,
    Template,
    Style,
    Props,
    Semantics,
    I18n,
    Import,
}

impl ParseDiagnosticCategory {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Syntax => "syntax",
            Self::Template => "template",
            Self::Style => "style",
            Self::Props => "props",
            Self::Semantics => "semantics",
            Self::I18n => "i18n",
            Self::Import => "import",
        }
    }
}

impl SourceSpan {
    pub const fn new(start: usize, end: usize) -> Self {
        Self { start, end }
    }

    pub const fn len(self) -> usize {
        self.end.saturating_sub(self.start)
    }
}

/// A validated attribute on a top-level component block.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BlockAttribute {
    pub name: String,
    pub value: String,
    /// The range of the complete attribute, including its name and value.
    pub span: SourceSpan,
    /// The range of the value without its surrounding quotes.
    pub value_span: SourceSpan,
}

/// Source metadata for one top-level `.mesh` block.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ComponentBlock {
    pub name: String,
    pub attributes: Vec<BlockAttribute>,
    /// The complete block, from the opening `<` through the closing `>`.
    pub span: SourceSpan,
    pub open_tag: SourceSpan,
    pub content: SourceSpan,
    pub close_tag: SourceSpan,
}

/// A parsed `<props>` block: the component's typed, defaulted configuration.
///
/// Each entry auto-projects to a `prop(name)` CSS reference, a reactive
/// `props.name` script field, and a generated settings-UI row. See
/// `docs/spec/03-components.md`.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct PropsBlock {
    pub props: Vec<PropDef>,
    pub span: SourceSpan,
}

/// A single declared prop.
#[derive(Debug, Clone, PartialEq)]
pub struct PropDef {
    pub name: String,
    /// The complete `name = { ... }` declaration.
    pub span: SourceSpan,
    pub ty: PropType,
    pub default: Option<PropValue>,
    pub label: Option<LocalizedLabel>,
    pub description: Option<LocalizedLabel>,
    /// Allowed values for `enum` props.
    pub options: Vec<String>,
    pub min: Option<f64>,
    pub max: Option<f64>,
    pub step: Option<f64>,
    pub unit: Option<String>,
    /// Whether the prop appears in the generated settings UI (default `true`).
    pub expose: bool,
    /// Whether the value is a credential: only the owning component reads it.
    pub secret: bool,
}

/// The validated value domain of a prop. Drives CSS projection, the Lua value
/// kind, the generated settings control, and use-site type checking.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PropType {
    Size,
    Number,
    Int,
    Bool,
    Enum,
    String,
    Color,
    Token,
    Duration,
    Icon,
    Module,
    Surface,
    App,
    Fill,
    Ref,
}

impl PropType {
    pub fn from_str(value: &str) -> Option<Self> {
        Some(match value {
            "size" => Self::Size,
            "number" => Self::Number,
            "int" => Self::Int,
            "bool" => Self::Bool,
            "enum" => Self::Enum,
            "string" => Self::String,
            "color" => Self::Color,
            "token" => Self::Token,
            "duration" => Self::Duration,
            "icon" => Self::Icon,
            "module" => Self::Module,
            "surface" => Self::Surface,
            "app" => Self::App,
            "fill" => Self::Fill,
            "ref" => Self::Ref,
            _ => return None,
        })
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Size => "size",
            Self::Number => "number",
            Self::Int => "int",
            Self::Bool => "bool",
            Self::Enum => "enum",
            Self::String => "string",
            Self::Color => "color",
            Self::Token => "token",
            Self::Duration => "duration",
            Self::Icon => "icon",
            Self::Module => "module",
            Self::Surface => "surface",
            Self::App => "app",
            Self::Fill => "fill",
            Self::Ref => "ref",
        }
    }

    pub fn lua_type(self) -> &'static str {
        match self {
            Self::Number | Self::Int | Self::Duration => "number",
            Self::Bool => "boolean",
            Self::Size
            | Self::Enum
            | Self::String
            | Self::Color
            | Self::Token
            | Self::Icon
            | Self::Module
            | Self::Surface
            | Self::App
            | Self::Fill
            | Self::Ref => "string",
        }
    }
}

/// A scalar prop value (used for `default`).
#[derive(Debug, Clone, PartialEq)]
pub enum PropValue {
    String(String),
    Number(f64),
    Bool(bool),
}

impl PropValue {
    pub fn type_name(&self) -> &'static str {
        match self {
            Self::String(_) => "string",
            Self::Number(_) => "number",
            Self::Bool(_) => "boolean",
        }
    }
}

/// JSON values that cannot cross the scalar prop boundary.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum JsonPropValueError {
    #[error("null is not a scalar prop value")]
    Null,
    #[error(
        "array values are not supported as props until an explicit structured prop type exists"
    )]
    Array,
    #[error(
        "object values are not supported as props until an explicit structured prop type exists"
    )]
    Object,
    #[error("number cannot be represented as a finite prop number")]
    InvalidNumber,
}

#[derive(Debug, Clone, PartialEq)]
pub struct PropValidationError {
    pub message: String,
}

impl std::fmt::Display for PropValidationError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.message)
    }
}

impl std::error::Error for PropValidationError {}

/// Validate the metadata of one normalized prop definition.
///
/// The parser calls this once after collecting and normalizing the declaration;
/// runtime value checks then only need to validate the incoming scalar value.
pub fn validate_prop_definition(def: &PropDef) -> Result<(), PropValidationError> {
    if def.ty == PropType::Enum && def.options.is_empty() {
        return Err(definition_error(
            def,
            "enum props require a non-empty `options` list",
        ));
    }
    if def.ty != PropType::Enum && !def.options.is_empty() {
        return Err(definition_error(
            def,
            "`options` is only valid for enum props",
        ));
    }

    for (index, option) in def.options.iter().enumerate() {
        if option.trim().is_empty() {
            return Err(definition_error(def, "enum options must not be empty"));
        }
        if option != option.trim() || CustomIdent::parse_string(option).is_err() {
            return Err(definition_error(
                def,
                &format!("enum option `{option}` is not a valid CSS identifier"),
            ));
        }
        if def.options[..index]
            .iter()
            .any(|previous| previous == option)
        {
            return Err(definition_error(
                def,
                &format!("enum option `{option}` is duplicated"),
            ));
        }
    }

    let has_numeric_constraints = def.min.is_some() || def.max.is_some() || def.step.is_some();
    if has_numeric_constraints && !supports_numeric_constraints(def.ty) {
        return Err(definition_error(
            def,
            "`min`, `max`, and `step` are only valid for size, number, int, or duration props",
        ));
    }

    if let Some(min) = def.min
        && !min.is_finite()
    {
        return Err(definition_error(def, "`min` must be finite"));
    }
    if let Some(max) = def.max
        && !max.is_finite()
    {
        return Err(definition_error(def, "`max` must be finite"));
    }
    if let (Some(min), Some(max)) = (def.min, def.max)
        && min > max
    {
        return Err(definition_error(
            def,
            "`min` must not be greater than `max`",
        ));
    }
    if let Some(step) = def.step {
        if !step.is_finite() || step <= 0.0 {
            return Err(definition_error(
                def,
                "`step` must be finite and greater than zero",
            ));
        }
        if def.ty == PropType::Int && step.fract() != 0.0 {
            return Err(definition_error(
                def,
                "int prop `step` must be a whole number",
            ));
        }
    }

    if let Some(unit) = &def.unit {
        if !is_valid_prop_unit(def.ty, unit) {
            return Err(definition_error(
                def,
                &format!("unit `{unit}` is not valid for `{}` props", def.ty.as_str()),
            ));
        }
    }

    Ok(())
}

fn definition_error(def: &PropDef, message: &str) -> PropValidationError {
    PropValidationError {
        message: format!("prop `{}` {message}", def.name),
    }
}

fn supports_numeric_constraints(ty: PropType) -> bool {
    matches!(
        ty,
        PropType::Size | PropType::Number | PropType::Int | PropType::Duration
    )
}

fn is_valid_prop_unit(ty: PropType, unit: &str) -> bool {
    let unit = unit.trim();
    if unit.is_empty() || unit.chars().any(char::is_whitespace) {
        return false;
    }

    let candidate = format!("1{unit}");
    match ty {
        PropType::Size => Size::parse_string(&candidate).is_ok(),
        PropType::Number | PropType::Int => {
            LengthValue::parse_string(&candidate).is_ok()
                || Percentage::parse_string(&candidate).is_ok()
                || Angle::parse_string(&candidate).is_ok()
                || Time::parse_string(&candidate).is_ok()
                || Resolution::parse_string(&candidate).is_ok()
        }
        _ => false,
    }
}

/// Normalize one value to the representation shared by settings, composition,
/// script state, CSS projection, and generated controls, then validate it.
///
/// The duration type is authored as either milliseconds or an `<n>ms` CSS
/// spelling, but its Lua/settings contract is milliseconds as a number. CSS
/// domain strings also discard insignificant surrounding whitespace here so a
/// value cannot change shape merely by crossing an ingress boundary.
pub fn normalize_prop_value(
    def: &PropDef,
    value: PropValue,
) -> Result<PropValue, PropValidationError> {
    let value = match (def.ty, value) {
        (PropType::Duration, PropValue::String(value)) => parse_duration_ms(&value)
            .map(PropValue::Number)
            .unwrap_or(PropValue::String(value)),
        (
            PropType::Size | PropType::Color | PropType::Token | PropType::Icon | PropType::Fill,
            PropValue::String(value),
        ) => PropValue::String(value.trim().to_string()),
        (_, value) => value,
    };
    validate_prop_value_raw(def, &value)?;
    Ok(value)
}

/// Validate a value without changing the caller's owned representation.
pub fn validate_prop_value(def: &PropDef, value: &PropValue) -> Result<(), PropValidationError> {
    normalize_prop_value(def, value.clone()).map(|_| ())
}

fn validate_prop_value_raw(def: &PropDef, value: &PropValue) -> Result<(), PropValidationError> {
    match def.ty {
        PropType::Size => validate_size_prop(def, value),
        PropType::Number => validate_number_prop(def, value),
        PropType::Int => validate_int_prop(def, value),
        PropType::Bool => match value {
            PropValue::Bool(_) => Ok(()),
            _ => Err(type_error(def, "boolean", value)),
        },
        PropType::Enum => match value {
            PropValue::String(value) if def.options.iter().any(|option| option == value) => Ok(()),
            PropValue::String(value) => Err(PropValidationError {
                message: format!(
                    "prop `{}` enum value `{}` is not one of `{}`",
                    def.name,
                    value,
                    def.options.join("`, `")
                ),
            }),
            _ => Err(type_error(def, "string enum value", value)),
        },
        PropType::String
        | PropType::Module
        | PropType::Surface
        | PropType::App
        | PropType::Fill
        | PropType::Ref => match value {
            PropValue::String(_) => Ok(()),
            _ => Err(type_error(def, "string", value)),
        },
        PropType::Color => validate_color_prop(def, value),
        PropType::Token => validate_token_prop(def, value),
        PropType::Duration => validate_duration_prop(def, value),
        PropType::Icon => validate_icon_prop(def, value),
    }
}

pub fn prop_value_to_css(def: &PropDef, value: &PropValue) -> Result<String, PropValidationError> {
    let value = normalize_prop_value(def, value.clone())?;
    Ok(match (def.ty, &value) {
        (PropType::Bool, PropValue::Bool(value)) => if *value { "1" } else { "0" }.to_string(),
        (PropType::Duration, PropValue::Number(value)) => {
            format!("{}ms", format_prop_number(*value))
        }
        (PropType::Int, PropValue::Number(value)) => format_prop_number(*value),
        (PropType::Token, PropValue::String(value)) if !is_css_var_reference(value.trim()) => {
            format!("var({})", token_prop_css_name(value))
        }
        (_, PropValue::String(value)) => value.clone(),
        (_, PropValue::Number(value)) => {
            let unit = def.unit.as_deref().unwrap_or("");
            format!("{}{}", format_prop_number(*value), unit)
        }
        (_, PropValue::Bool(value)) => if *value { "1" } else { "0" }.to_string(),
    })
}

pub fn prop_value_to_json(value: &PropValue) -> serde_json::Value {
    match value {
        PropValue::String(s) => serde_json::Value::String(s.clone()),
        PropValue::Number(n) => serde_json::json!(n),
        PropValue::Bool(b) => serde_json::Value::Bool(*b),
    }
}

/// Derive the settings schema projected by a component's exposed props.
///
/// This lives with the prop grammar so graph discovery, the compiler, the LSP,
/// and settings UI cannot grow separate schema translations.
pub fn props_settings_schema(block: Option<&PropsBlock>) -> Option<serde_json::Value> {
    let block = block?;
    let mut properties = serde_json::Map::new();
    for def in &block.props {
        if !def.expose {
            continue;
        }
        let mut field = serde_json::Map::new();
        field.insert(
            "type".into(),
            serde_json::Value::String(def.ty.as_str().into()),
        );
        if let Some(default) = &def.default {
            field.insert("default".into(), prop_value_to_json(default));
        }
        if let Some(label) = &def.label {
            field.insert("label".into(), localized_label_to_json(label));
        }
        if let Some(description) = &def.description {
            field.insert("description".into(), localized_label_to_json(description));
        }
        if !def.options.is_empty() {
            field.insert(
                "enum".into(),
                serde_json::Value::Array(
                    def.options
                        .iter()
                        .map(|option| serde_json::Value::String(option.clone()))
                        .collect(),
                ),
            );
        }
        if let Some(min) = def.min {
            field.insert("minimum".into(), serde_json::json!(min));
        }
        if let Some(max) = def.max {
            field.insert("maximum".into(), serde_json::json!(max));
        }
        if let Some(step) = def.step {
            field.insert("step".into(), serde_json::json!(step));
        }
        if let Some(unit) = &def.unit {
            field.insert("unit".into(), serde_json::Value::String(unit.clone()));
        }
        if def.secret {
            field.insert("secret".into(), serde_json::Value::Bool(true));
        }
        properties.insert(def.name.clone(), serde_json::Value::Object(field));
    }
    (!properties.is_empty())
        .then(|| serde_json::json!({ "type": "object", "properties": properties }))
}

/// Return the normalized public prop declarations exposed by a component.
///
/// The parser has already applied defaults and validated the complete
/// declaration by the time this projection is requested. Keeping the public
/// projection as typed `PropDef` values lets compiler and host import
/// boundaries share the same value grammar without reparsing settings JSON.
pub fn normalized_public_prop_schema(block: Option<&PropsBlock>) -> Vec<PropDef> {
    block
        .map(|block| {
            block
                .props
                .iter()
                .filter(|definition| definition.expose)
                .cloned()
                .collect()
        })
        .unwrap_or_default()
}

fn localized_label_to_json(label: &LocalizedLabel) -> serde_json::Value {
    match label {
        LocalizedLabel::Literal(text) => serde_json::Value::String(text.clone()),
        LocalizedLabel::Translation { key, fallback } => {
            let mut object = serde_json::Map::new();
            object.insert("t".into(), serde_json::Value::String(key.clone()));
            if let Some(fallback) = fallback {
                object.insert(
                    "fallback".into(),
                    serde_json::Value::String(fallback.clone()),
                );
            }
            serde_json::Value::Object(object)
        }
    }
}

pub fn json_to_prop_value(value: serde_json::Value) -> Result<PropValue, JsonPropValueError> {
    match value {
        serde_json::Value::String(s) => Ok(PropValue::String(s)),
        serde_json::Value::Number(n) => n
            .as_f64()
            .map(PropValue::Number)
            .ok_or(JsonPropValueError::InvalidNumber),
        serde_json::Value::Bool(b) => Ok(PropValue::Bool(b)),
        serde_json::Value::Null => Err(JsonPropValueError::Null),
        serde_json::Value::Array(_) => Err(JsonPropValueError::Array),
        serde_json::Value::Object(_) => Err(JsonPropValueError::Object),
    }
}

/// Convert a JSON value to the scalar prop domain without taking ownership.
pub fn json_to_prop_value_ref(value: &serde_json::Value) -> Result<PropValue, JsonPropValueError> {
    match value {
        serde_json::Value::String(value) => Ok(PropValue::String(value.clone())),
        serde_json::Value::Number(value) => value
            .as_f64()
            .map(PropValue::Number)
            .ok_or(JsonPropValueError::InvalidNumber),
        serde_json::Value::Bool(value) => Ok(PropValue::Bool(*value)),
        serde_json::Value::Null => Err(JsonPropValueError::Null),
        serde_json::Value::Array(_) => Err(JsonPropValueError::Array),
        serde_json::Value::Object(_) => Err(JsonPropValueError::Object),
    }
}

/// Parse a static component attribute according to a child's prop type and
/// return the same normalized value used by every JSON/runtime ingress.
///
/// Static attributes are lexed as text, so numeric, boolean, and duration
/// literals need a type-directed parse. Dynamic bindings must use
/// [`json_to_prop_value_ref`] instead and never receive this literal syntax
/// treatment.
pub fn parse_prop_literal(def: &PropDef, value: &str) -> Result<PropValue, PropValidationError> {
    let value = match def.ty {
        PropType::Bool => match value.trim() {
            "" | "true" | "1" => PropValue::Bool(true),
            "false" | "0" => PropValue::Bool(false),
            _ => PropValue::String(value.to_string()),
        },
        PropType::Size | PropType::Number | PropType::Int => value
            .trim()
            .parse::<f64>()
            .map(PropValue::Number)
            .unwrap_or_else(|_| PropValue::String(value.to_string())),
        PropType::Duration => PropValue::String(value.to_string()),
        PropType::Enum
        | PropType::String
        | PropType::Color
        | PropType::Token
        | PropType::Icon
        | PropType::Module
        | PropType::Surface
        | PropType::App
        | PropType::Fill
        | PropType::Ref => PropValue::String(value.to_string()),
    };
    normalize_prop_value(def, value)
}

fn validate_size_prop(def: &PropDef, value: &PropValue) -> Result<(), PropValidationError> {
    match value {
        PropValue::Number(n) => validate_numeric_bounds(def, *n),
        PropValue::String(value) if is_css_size_value(value) => Ok(()),
        PropValue::String(value) => Err(PropValidationError {
            message: format!(
                "prop `{}` size value `{value}` is not a valid CSS size",
                def.name
            ),
        }),
        _ => Err(type_error(def, "CSS size string or number", value)),
    }
}

fn validate_number_prop(def: &PropDef, value: &PropValue) -> Result<(), PropValidationError> {
    match value {
        PropValue::Number(n) => validate_numeric_bounds(def, *n),
        _ => Err(type_error(def, "number", value)),
    }
}

fn validate_int_prop(def: &PropDef, value: &PropValue) -> Result<(), PropValidationError> {
    match value {
        PropValue::Number(n) if n.fract() == 0.0 => validate_numeric_bounds(def, *n),
        PropValue::Number(n) => Err(PropValidationError {
            message: format!("prop `{}` int value `{n}` must be a whole number", def.name),
        }),
        _ => Err(type_error(def, "integer", value)),
    }
}

fn validate_color_prop(def: &PropDef, value: &PropValue) -> Result<(), PropValidationError> {
    match value {
        PropValue::String(value) if is_css_color_value(value) => Ok(()),
        PropValue::String(value) => Err(PropValidationError {
            message: format!(
                "prop `{}` color value `{value}` is not a valid color",
                def.name
            ),
        }),
        _ => Err(type_error(def, "color string", value)),
    }
}

fn validate_token_prop(def: &PropDef, value: &PropValue) -> Result<(), PropValidationError> {
    match value {
        PropValue::String(value) if is_token_value(value) => Ok(()),
        PropValue::String(value) => Err(PropValidationError {
            message: format!(
                "prop `{}` token value `{value}` is not a valid theme token reference",
                def.name
            ),
        }),
        _ => Err(type_error(def, "theme token string", value)),
    }
}

fn validate_duration_prop(def: &PropDef, value: &PropValue) -> Result<(), PropValidationError> {
    match value {
        PropValue::Number(n) => validate_numeric_bounds(def, *n),
        PropValue::String(value) if parse_duration_ms(value).is_some() => Ok(()),
        PropValue::String(value) => Err(PropValidationError {
            message: format!(
                "prop `{}` duration value `{value}` must be a number or `<n>ms`",
                def.name
            ),
        }),
        _ => Err(type_error(def, "duration number or string", value)),
    }
}

fn validate_icon_prop(def: &PropDef, value: &PropValue) -> Result<(), PropValidationError> {
    match value {
        PropValue::String(value) if is_icon_name(value) => Ok(()),
        PropValue::String(value) => Err(PropValidationError {
            message: format!(
                "prop `{}` icon value `{value}` is not a valid logical icon name",
                def.name
            ),
        }),
        _ => Err(type_error(def, "icon name string", value)),
    }
}

fn validate_numeric_bounds(def: &PropDef, value: f64) -> Result<(), PropValidationError> {
    if !value.is_finite() {
        return Err(PropValidationError {
            message: format!("prop `{}` value {value} must be finite", def.name),
        });
    }
    if let Some(min) = def.min
        && value < min
    {
        return Err(PropValidationError {
            message: format!("prop `{}` value {value} is below minimum {min}", def.name),
        });
    }
    if let Some(max) = def.max
        && value > max
    {
        return Err(PropValidationError {
            message: format!("prop `{}` value {value} is above maximum {max}", def.name),
        });
    }
    Ok(())
}

fn type_error(def: &PropDef, expected: &str, value: &PropValue) -> PropValidationError {
    PropValidationError {
        message: format!(
            "prop `{}` expects {}, got {}",
            def.name,
            expected,
            value.type_name()
        ),
    }
}

/// Decimal text for a finite prop number. `f64`'s `Display` never uses an
/// exponent, so integral values beyond `i64` keep their magnitude.
fn format_prop_number(n: f64) -> String {
    if n == 0.0 {
        "0".to_string()
    } else {
        n.to_string()
    }
}

fn is_css_size_value(value: &str) -> bool {
    let trimmed = value.trim();
    Size::parse_string(trimmed).is_ok() || is_css_var_reference(trimmed)
}

fn is_css_color_value(value: &str) -> bool {
    let trimmed = value.trim();
    CssColor::parse_string(trimmed).is_ok() || is_css_var_reference(trimmed)
}

fn is_token_value(value: &str) -> bool {
    let trimmed = value.trim();
    if trimmed.is_empty() {
        return false;
    }
    if is_css_var_reference(trimmed) {
        return true;
    }
    trimmed.split('.').all(|part| !part.is_empty())
        && DashedIdent::parse_string(&token_prop_css_name(trimmed)).is_ok()
}

fn token_prop_css_name(value: &str) -> String {
    let value = value.trim();
    if value.starts_with("--") {
        value.to_owned()
    } else {
        format!("--{}", value.replace('.', "-"))
    }
}

fn is_css_var_reference(value: &str) -> bool {
    let Some(inner) = value
        .strip_prefix("var(")
        .and_then(|value| value.strip_suffix(')'))
    else {
        return false;
    };
    let name = inner.split_once(',').map_or(inner, |(name, _)| name).trim();
    DashedIdent::parse_string(name).is_ok()
}

fn parse_duration_ms(value: &str) -> Option<f64> {
    let trimmed = value.trim();
    if let Some(ms) = trimmed.strip_suffix("ms") {
        return ms
            .trim()
            .parse::<f64>()
            .ok()
            .filter(|value| value.is_finite());
    }
    trimmed
        .parse::<f64>()
        .ok()
        .filter(|value| value.is_finite())
}

fn is_icon_name(value: &str) -> bool {
    !value.trim().is_empty()
        && value
            .chars()
            .all(|ch| ch.is_ascii_alphanumeric() || matches!(ch, '-' | '_' | ':' | '.'))
}

/// A user-facing prop label/description: a literal or an i18n reference.
///
/// Mirrors `LocalizedText` in `mesh-core-module`; kept independent here so the
/// component crate stays free of runtime dependencies.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LocalizedLabel {
    Literal(String),
    Translation {
        key: String,
        fallback: Option<String>,
    },
}

/// A script block with its language, source code, and parser-derived metadata.
#[derive(Debug, Clone)]
pub struct ScriptBlock {
    pub lang: ScriptLang,
    pub source: String,
    pub metadata: ScriptMetadata,
    /// The script body in the owning `.mesh` source.
    pub span: SourceSpan,
    /// The 1-based `.mesh` line holding the first byte of `source`.
    pub line: usize,
}

/// Metadata collected from a Luau script by the component parser.
///
/// The metadata is deliberately shared by compiler and editor tooling.  It is
/// derived from the Luau AST rather than from source lines, so comments,
/// strings, multiline calls, and nested expressions cannot make consumers
/// disagree about what the script declares. Syntax-aware lexer recovery adds
/// only the member paths that a fallible AST had to discard while the user was
/// editing an incomplete statement.
#[derive(Debug, Clone, Default)]
pub struct ScriptMetadata {
    pub string_calls: Vec<ScriptStringCall>,
    /// Lexical bindings visible where template closures are appended to the chunk.
    pub lexical_bindings: Vec<String>,
    pub state_vars: Vec<String>,
    pub service_bindings: Vec<(String, String)>,
    pub functions: Vec<String>,
    pub public_functions: Vec<String>,
    pub required_aliases: Vec<String>,
    pub interface_proxies: std::collections::HashMap<String, String>,
    /// Interface event members subscribed to by a statically resolvable proxy.
    /// Each entry is `(interface, event)`, for example
    /// `("mesh.audio", "VolumeChanged")`.
    pub interface_event_subscriptions: Vec<(String, String)>,
    /// State fields found in backend service payload tables.
    pub backend_state_fields: Vec<String>,
    /// Global `on_command_<name>` functions exposed by a backend service.
    pub backend_commands: Vec<String>,
    pub symbols: Vec<ScriptSymbol>,
    pub element_ref_aliases: Vec<ScriptAlias>,
    /// Dotted member paths observed in the Luau AST, with one span per
    /// identifier. Editor consumers use these spans for syntax-aware
    /// diagnostics without rescanning comments or string literals.
    pub member_accesses: Vec<ScriptMemberAccess>,
}

/// A direct Luau call's static first string argument, relative to its script.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ScriptStringCall {
    pub callee: String,
    pub argument: String,
    pub span: SourceSpan,
}

/// A dotted Luau member path and the source span of each path component.
///
/// The path is intentionally parser-owned metadata. Consumers that need to
/// validate a particular host object can decide which roots are meaningful
/// without having to implement a second Luau scanner.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ScriptMemberAccess {
    pub path: Vec<String>,
    pub spans: Vec<SourceSpan>,
}

/// A script symbol and its source location, relative to the script block.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ScriptSymbol {
    pub name: String,
    pub kind: ScriptSymbolKind,
    pub span: SourceSpan,
}

/// The kinds of symbols exported by a component script or made available to
/// editor navigation.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ScriptSymbolKind {
    Function,
    Variable,
}

/// A script alias used for element-reference tooling.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ScriptAlias {
    pub alias: String,
    pub target: ScriptAliasTarget,
}

/// The target of a script alias.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ScriptAliasTarget {
    Ref(String),
    CurrentTarget,
}

/// Supported scripting languages.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ScriptLang {
    Luau,
    JavaScript,
    TypeScript,
}

#[cfg(test)]
mod prop_value_conversion_tests {
    use super::*;

    #[test]
    fn json_prop_conversion_accepts_only_scalars() {
        let values = [
            serde_json::json!("text"),
            serde_json::json!(42.5),
            serde_json::json!(true),
            serde_json::Value::Null,
            serde_json::json!({"nested": [1, 2, 3]}),
            serde_json::json!(["a", "b"]),
        ];

        for value in values {
            assert_eq!(
                json_to_prop_value_ref(&value),
                json_to_prop_value(value.clone())
            );
        }

        assert_eq!(
            json_to_prop_value_ref(&serde_json::json!(["a", "b"])),
            Err(JsonPropValueError::Array)
        );
        assert_eq!(
            json_to_prop_value(serde_json::json!({"nested": [1, 2, 3]})),
            Err(JsonPropValueError::Object)
        );
        assert_eq!(
            json_to_prop_value_ref(&serde_json::Value::Null),
            Err(JsonPropValueError::Null)
        );
    }

    #[test]
    fn module_qualified_token_references_are_css_values() {
        for value in [
            r"var(--\@mesh\/tapedeck-deck\.deck\.metal)",
            r"var(--\@acme\/panel\.v2\.glass\.tint, #fff)",
        ] {
            assert!(is_css_color_value(value), "{value}");
            assert!(is_css_size_value(value), "{value}");
        }
        assert!(!is_css_color_value("var(--@mesh/deck.metal)"));
    }

    #[test]
    fn prop_literals_share_normalization_and_constraint_validation() {
        let component = parse_component(
            r#"
<props>
{
    delay = { type = "duration", default = "120ms", min = 0, max = 500 },
}
</props>
<template><box /></template>
"#,
        )
        .expect("component with duration prop");
        let definition = &component.props.expect("props block").props[0];

        assert_eq!(
            definition.default,
            Some(PropValue::Number(120.0)),
            "duration defaults use the Lua/settings number representation"
        );
        assert_eq!(
            parse_prop_literal(definition, " 240ms "),
            Ok(PropValue::Number(240.0))
        );
        assert!(parse_prop_literal(definition, "600ms").is_err());
        assert_eq!(
            normalize_prop_value(definition, PropValue::String("300ms".into())),
            Ok(PropValue::Number(300.0))
        );
    }

    #[test]
    fn numeric_props_keep_their_value_in_css_beyond_the_i64_range() {
        let component = parse_component(
            r#"
<props>
{
    count = { type = "int", default = 1 },
    ratio = { type = "number", default = 1 },
    wait = { type = "duration", default = 1 },
}
</props>
<template><box /></template>
"#,
        )
        .expect("component with numeric props");
        let props = component.props.expect("props block").props;
        let css = |name: &str, value: f64| {
            let definition = props.iter().find(|prop| prop.name == name).unwrap();
            prop_value_to_css(definition, &PropValue::Number(value)).unwrap()
        };

        assert_eq!(css("count", 1e20), "100000000000000000000");
        assert_eq!(css("count", -1e20), "-100000000000000000000");
        assert_eq!(css("count", 42.0), "42");
        assert_eq!(css("ratio", 1e20), "100000000000000000000");
        assert_eq!(css("ratio", -0.0), "0");
        assert_eq!(css("ratio", 0.25), "0.25");
        assert_eq!(css("wait", 1e20), "100000000000000000000ms");
    }

    #[test]
    fn token_props_project_dashed_dotted_and_var_forms_to_css_references() {
        let component = parse_component(
            r#"
<props>
{
    accent = { type = "token", default = "color-primary" },
}
</props>
<template><box /></template>
"#,
        )
        .expect("component with token prop");
        let definition = &component.props.expect("props block").props[0];

        for (authored, css) in [
            ("color-primary", "var(--color-primary)"),
            ("color.on-surface", "var(--color-on-surface)"),
            (" --spacing-md ", "var(--spacing-md)"),
            ("var(--color-primary, red)", "var(--color-primary, red)"),
        ] {
            assert_eq!(
                prop_value_to_css(definition, &PropValue::String(authored.into())),
                Ok(css.to_owned()),
                "{authored}"
            );
        }
        for invalid in [
            "",
            "color..primary",
            "#123456",
            "@alice/widget.color.accent",
        ] {
            assert!(
                parse_prop_literal(definition, invalid).is_err(),
                "{invalid}"
            );
        }
    }
}
