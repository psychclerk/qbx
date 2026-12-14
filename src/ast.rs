//! QBX AST definitions.

use std::fmt;

#[derive(Debug, Clone, PartialEq)]
pub struct Span { pub line: usize, pub col: usize }

#[derive(Debug, Clone, PartialEq)]
pub enum TypeAnno {
    Int, Float, String, Bool, List, Dict,
    Class(String),
    Any, // no annotation
}

impl TypeAnno {
    pub fn name(&self) -> &str {
        match self {
            TypeAnno::Int => "INT", TypeAnno::Float => "FLOAT", TypeAnno::String => "STRING",
            TypeAnno::Bool => "BOOL", TypeAnno::List => "LIST", TypeAnno::Dict => "DICT",
            TypeAnno::Class(c) => c.as_str(), TypeAnno::Any => "ANY",
        }
    }
}

#[derive(Debug, Clone)]
pub enum Expr {
    IntLit(i64, Span),
    FloatLit(f64, Span),
    StrLit(String, Span),
    BoolLit(bool, Span),
    NullLit(Span),
    Ident(String, Span),
    ListLit(Vec<Expr>, Span),
    DictLit(Vec<(String, Expr)>, Span), // ordered key/value pairs
    Index(Box<Expr>, Box<Expr>, Span),          // a[i]
    Member(Box<Expr>, String, Span),            // a.b
    MethodCall(Box<Expr>, String, Vec<Expr>, Span), // obj.M(args)
    Call(String, Vec<Expr>, Span),              // bare-name call F(args)
    Unary(String, Box<Expr>, Span),             // op expr  (NOT, -, +)
    Binary(String, Box<Expr>, Box<Expr>, Span),
    Assign(Box<Expr>, Box<Expr>, Span),         // lvalue = rvalue
    Paren(Box<Expr>, Span),
    InterpStr(String, Span),                    // raw interpolation template (handled at parse-time)
}

#[derive(Debug, Clone)]
pub enum Stmt {
    Dim { name: String, ty: TypeAnno, init: Option<Expr>, is_global: bool, span: Span },
    Assign(Expr, Expr, Span),
    ExprStmt(Expr, Span),
    Print(Vec<Expr>, Span),                     // multiple args printed separated by space
    Input(String, Option<Expr>, Span),          // var, optional prompt
    If { branches: Vec<(Expr, Vec<Stmt>)>, else_body: Option<Vec<Stmt>>, span: Span },
    For { var: String, from: Expr, to: Expr, step: Option<Expr>, body: Vec<Stmt>, span: Span },
    ForEach { var: String, coll: Expr, body: Vec<Stmt>, span: Span },
    While { cond: Expr, body: Vec<Stmt>, span: Span },
    DoLoop { cond: Option<Expr>, cond_is_pre: bool, until: bool, body: Vec<Stmt>, span: Span },
    Select { subject: Expr, cases: Vec<(Vec<Expr>, Vec<Stmt>)>, default: Option<Vec<Stmt>>, span: Span },
    ExitFor(Span), ExitWhile(Span), ExitDo(Span),
    Return(Option<Expr>, Span),
    FunctionDef(FunctionDef),
    SubDef(SubDef),
    ClassDef(ClassDef),
    TryCatch { body: Vec<Stmt>, catch_var: Option<String>, catch_body: Vec<Stmt>, finally_body: Option<Vec<Stmt>>, span: Span },
    Throw(Expr, Span),
    /// A GUI block parsed as a hierarchical structure.
    GuiBlock(GuiNode),
}

#[derive(Debug, Clone)]
pub struct Param { pub name: String, pub ty: TypeAnno, pub span: Span }

#[derive(Debug, Clone)]
pub struct FunctionDef {
    pub name: String,
    pub params: Vec<Param>,
    pub ret: TypeAnno,
    pub body: Vec<Stmt>,
    pub span: Span,
}

#[derive(Debug, Clone)]
pub struct SubDef {
    pub name: String,
    pub params: Vec<Param>,
    pub body: Vec<Stmt>,
    pub span: Span,
}

#[derive(Debug, Clone)]
pub struct ClassDef {
    pub name: String,
    pub fields: Vec<(String, TypeAnno, Option<Expr>)>, // name, type, default init
    pub methods: Vec<FunctionDef>,
    pub span: Span,
}

/// A GUI element node (window, layout, control, etc.)
#[derive(Debug, Clone)]
pub struct GuiNode {
    pub kind: String,           // WINDOW, BUTTON, TEXTBOX ...
    pub name: Option<String>,   // optional identifier (e.g. window/var name)
    pub span: Span,
    pub attrs: Vec<(String, Expr)>,   // scalar attributes: TITLE "x", MIN 0 ...
    pub children: Vec<GuiNode>,
    pub events: Vec<(String, String, Vec<Expr>)>, // (ONCLICK, "SAVE_PATIENT", [args])
}

impl fmt::Display for Span {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}:{}", self.line, self.col)
    }
}

#[derive(Debug, Clone)]
pub struct Module {
    pub statements: Vec<Stmt>,
    pub filename: String,
}
