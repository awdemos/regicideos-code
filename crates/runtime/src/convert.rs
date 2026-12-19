use std::collections::BTreeMap;

use monty_types::{CallArgs, MontyObject, ObjectRef};
use serde_json::{Map, Number, Value};

use crate::{HostArguments, RuntimeError};

pub(crate) fn arguments_to_host(args: &CallArgs) -> Result<HostArguments, RuntimeError> {
    let positional = args
        .args()
        .map(monty_to_json)
        .collect::<Result<Vec<_>, _>>()?;
    let keyword = args
        .kwargs()
        .map(|(key, value)| {
            let name = key.as_str().ok_or_else(|| RuntimeError::Conversion {
                message: "keyword argument name is not a string".to_owned(),
            })?;
            Ok((name.to_owned(), monty_to_json(value)?))
        })
        .collect::<Result<BTreeMap<_, _>, RuntimeError>>()?;
    Ok(HostArguments {
        positional,
        keyword,
    })
}

pub(crate) fn monty_to_json(value: ObjectRef<'_>) -> Result<Value, RuntimeError> {
    monty_to_json_at(value, 0)
}

fn monty_to_json_at(value: ObjectRef<'_>, depth: usize) -> Result<Value, RuntimeError> {
    if depth > 64 {
        return Err(RuntimeError::Conversion {
            message: "value nesting exceeds 64 levels".to_owned(),
        });
    }
    if value.type_name() == "NoneType" {
        return Ok(Value::Null);
    }
    if let Some(value) = value.as_bool() {
        return Ok(Value::Bool(value));
    }
    if let Some(value) = value.as_int() {
        return Ok(Value::Number(value.into()));
    }
    if value.type_name() == "float" {
        let value = value.as_float().ok_or_else(|| RuntimeError::Conversion {
            message: "float cannot be represented".to_owned(),
        })?;
        return Number::from_f64(value).map(Value::Number).ok_or_else(|| {
            RuntimeError::Conversion {
                message: "non-finite floats are not JSON values".to_owned(),
            }
        });
    }
    if let Some(value) = value.as_str() {
        return Ok(Value::String(value.to_owned()));
    }
    if let Some(items) = value.items() {
        return items
            .into_iter()
            .map(|item| monty_to_json_at(item, depth + 1))
            .collect::<Result<Vec<_>, _>>()
            .map(Value::Array);
    }
    if let Some(pairs) = value.pairs() {
        let mut object = Map::new();
        for (key, value) in pairs {
            let key = key.as_str().ok_or_else(|| RuntimeError::Conversion {
                message: "object key is not a string".to_owned(),
            })?;
            object.insert(key.to_owned(), monty_to_json_at(value, depth + 1)?);
        }
        return Ok(Value::Object(object));
    }
    Err(RuntimeError::Conversion {
        message: format!("unsupported Monty value type: {}", value.type_name()),
    })
}

pub(crate) fn json_to_monty(value: &Value) -> Result<MontyObject, RuntimeError> {
    match value {
        Value::Null => Ok(MontyObject::none()),
        Value::Bool(value) => Ok(MontyObject::bool(*value)),
        Value::Number(value) => {
            if let Some(value) = value.as_i64() {
                Ok(MontyObject::int(value))
            } else if let Some(value) = value.as_u64().and_then(|value| i64::try_from(value).ok()) {
                Ok(MontyObject::int(value))
            } else if let Some(value) = value.as_f64().filter(|value| value.is_finite()) {
                Ok(MontyObject::float(value))
            } else {
                Err(RuntimeError::Conversion {
                    message: "JSON number is outside the supported range".to_owned(),
                })
            }
        }
        Value::String(value) => Ok(MontyObject::string(value)),
        Value::Array(values) => values
            .iter()
            .map(json_to_monty)
            .collect::<Result<Vec<_>, _>>()
            .map(MontyObject::list),
        Value::Object(values) => values
            .iter()
            .map(|(key, value)| Ok((MontyObject::string(key), json_to_monty(value)?)))
            .collect::<Result<Vec<_>, RuntimeError>>()
            .map(MontyObject::dict),
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn nested_json_round_trip_preserves_supported_values() {
        let original = json!({"items": [null, true, 42, 1.5, "text"], "nested": {"x": 1}});
        let monty = json_to_monty(&original).expect("JSON converts to Monty");
        let actual = monty_to_json(monty.as_ref()).expect("Monty converts to JSON");
        assert_eq!(actual, original);
    }

    #[test]
    fn non_finite_float_is_rejected() {
        let error = json_to_monty(
            &serde_json::Number::from_f64(f64::NAN).map_or(Value::Null, Value::Number),
        );
        assert!(error.is_ok());
        let monty = MontyObject::float(f64::NAN);
        assert!(monty_to_json(monty.as_ref()).is_err());
    }
}
