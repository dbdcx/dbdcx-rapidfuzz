//! The arguments of a call: columns of the batches, or constants of the call. The strings can be either; the options,
//! like DuckDB's, are constants.

use dbdcx::Error;
use dbdcx::arrow_array::cast::AsArray;
use dbdcx::arrow_array::types::{Float32Type, Float64Type, Int16Type, Int32Type, Int64Type};
use dbdcx::arrow_array::{Array, ArrayRef, GenericListArray, RecordBatch, StringArray};
use dbdcx::arrow_schema::DataType;
use dbdcx::functions::{Metadata, read_batch};
use dbdcx::schemas::functions::ArgumentSource;

/// Where the value of an argument is.
enum Argument {
    /// The column of the batches at this index
    Column(usize),
    /// One value
    Constant(ArrayRef),
    /// A constant that planning does not know yet
    Unknown,
}

pub struct Arguments {
    function: String,
    arguments: Vec<Argument>,
}

impl Arguments {
    pub fn new(metadata: &Metadata) -> Result<Self, Error> {
        let function = metadata.name().to_owned();
        let root = metadata.root();
        let constants = root
            .scalar_arguments()
            .map(|values| read_batch(values.bytes()))
            .transpose()?;
        let mut arguments = vec![];
        for (position, argument) in root.arguments().unwrap_or_default().iter().enumerate() {
            let invalid = |problem| Error::new(format!("{function}: argument {} {problem}", position + 1));
            let argument = argument
                .data_as_scalar_argument()
                .ok_or_else(|| invalid("is not a scalar"))?;
            arguments.push(if argument.source() == ArgumentSource::Input {
                Argument::Column(argument.field_index() as usize)
            } else if !argument.value_available() {
                Argument::Unknown
            } else {
                let column = constants
                    .as_ref()
                    .and_then(|constants| constants.columns().get(argument.field() as usize));
                Argument::Constant(column.ok_or_else(|| invalid("has no value"))?.clone())
            });
        }
        Ok(Self { function, arguments })
    }

    /// In the execution, every constant is known.
    pub fn known(self) -> Result<Self, Error> {
        match self
            .arguments
            .iter()
            .position(|argument| matches!(argument, Argument::Unknown))
        {
            Some(position) => Err(self.error(format!("argument {} is not known", position + 1))),
            None => Ok(self),
        }
    }

    /// The name of the function, for errors
    pub fn function(&self) -> &str {
        &self.function
    }

    pub fn error(&self, problem: impl std::fmt::Display) -> Error {
        Error::new(format!("{}: {problem}", self.function))
    }

    /// The strings of the argument at this position for a batch.
    pub fn strings<'a>(&'a self, position: usize, batch: &'a RecordBatch) -> Result<Strings<'a>, Error> {
        let array = match self.arguments.get(position) {
            Some(Argument::Column(index)) => batch.columns().get(*index),
            Some(Argument::Constant(array)) => Some(array),
            _ => None,
        };
        let array = array.ok_or_else(|| self.error(format!("argument {} is missing", position + 1)))?;
        let strings = array
            .as_string_opt::<i32>()
            .ok_or_else(|| self.error(format!("argument {} is not a Varchar", position + 1)))?;
        Ok(match self.arguments[position] {
            Argument::Column(_) => Strings::Column(strings),
            _ => Strings::Constant((!strings.is_empty() && strings.is_valid(0)).then(|| strings.value(0))),
        })
    }

    /// The lists of strings of the argument at this position for a batch.
    pub fn lists<'a>(&'a self, position: usize, batch: &'a RecordBatch) -> Result<Lists<'a>, Error> {
        let array = match self.arguments.get(position) {
            Some(Argument::Column(index)) => batch.columns().get(*index),
            Some(Argument::Constant(array)) => Some(array),
            _ => None,
        };
        let array = array.ok_or_else(|| self.error(format!("argument {} is missing", position + 1)))?;
        let lists = array.as_list_opt::<i32>();
        let lists = lists.filter(|lists| lists.value_type() == DataType::Utf8);
        let lists = lists.ok_or_else(|| self.error(format!("argument {} is not a list of Varchar", position + 1)))?;
        Ok(match self.arguments[position] {
            Argument::Column(_) => Lists::Column(lists),
            _ => Lists::Constant((!lists.is_empty() && lists.is_valid(0)).then(|| lists.value(0))),
        })
    }

    /// The value of an option, None if it is NULL, left out, or not known yet in planning.
    fn option(&self, position: usize, name: &str) -> Result<Option<&ArrayRef>, Error> {
        match self.arguments.get(position) {
            None | Some(Argument::Unknown) => Ok(None),
            Some(Argument::Column(_)) => Err(self.error(format!("{name} must be a constant"))),
            Some(Argument::Constant(array)) => Ok((!array.is_empty() && array.is_valid(0)).then_some(array)),
        }
    }

    pub fn integer(&self, position: usize, name: &str) -> Result<Option<i64>, Error> {
        let Some(array) = self.option(position, name)? else {
            return Ok(None);
        };
        let value = match array.data_type() {
            DataType::Int16 => array.as_primitive::<Int16Type>().value(0).into(),
            DataType::Int32 => array.as_primitive::<Int32Type>().value(0).into(),
            DataType::Int64 => array.as_primitive::<Int64Type>().value(0),
            _ => return Err(self.error(format!("{name} must be a BigInt"))),
        };
        Ok(Some(value))
    }

    pub fn double(&self, position: usize, name: &str) -> Result<Option<f64>, Error> {
        let Some(array) = self.option(position, name)? else {
            return Ok(None);
        };
        let value = match array.data_type() {
            DataType::Float32 => array.as_primitive::<Float32Type>().value(0).into(),
            DataType::Float64 => array.as_primitive::<Float64Type>().value(0),
            DataType::Int16 | DataType::Int32 | DataType::Int64 => self.integer(position, name)?.unwrap_or(0) as f64,
            _ => return Err(self.error(format!("{name} must be a Double"))),
        };
        Ok(Some(value))
    }

    pub fn boolean(&self, position: usize, name: &str) -> Result<Option<bool>, Error> {
        let Some(array) = self.option(position, name)? else {
            return Ok(None);
        };
        let booleans = array
            .as_boolean_opt()
            .ok_or_else(|| self.error(format!("{name} must be a Bool")))?;
        Ok(Some(booleans.value(0)))
    }

    pub fn string(&self, position: usize, name: &str) -> Result<Option<&str>, Error> {
        let Some(array) = self.option(position, name)? else {
            return Ok(None);
        };
        let strings = array
            .as_string_opt::<i32>()
            .ok_or_else(|| self.error(format!("{name} must be a Varchar")))?;
        Ok(Some(strings.value(0)))
    }
}

/// The strings of an argument, by row.
pub enum Strings<'a> {
    Column(&'a StringArray),
    Constant(Option<&'a str>),
}

impl<'a> Strings<'a> {
    pub fn get(&self, row: usize) -> Option<&'a str> {
        match self {
            Self::Column(strings) => strings.is_valid(row).then(|| strings.value(row)),
            Self::Constant(value) => *value,
        }
    }
}

/// The lists of strings of an argument, by row.
pub enum Lists<'a> {
    Column(&'a GenericListArray<i32>),
    Constant(Option<ArrayRef>),
}

impl Lists<'_> {
    /// The strings of the list of a row, None for NULL
    pub fn get(&self, row: usize) -> Option<ArrayRef> {
        match self {
            Self::Column(lists) => lists.is_valid(row).then(|| lists.value(row)),
            Self::Constant(value) => value.clone(),
        }
    }
}

/// Strings as characters, in buffers that are reused from row to row.
#[derive(Default)]
pub struct Chars(Vec<char>);

impl Chars {
    pub fn of(&mut self, text: &str) -> &[char] {
        self.0.clear();
        self.0.extend(text.chars());
        &self.0
    }
}
