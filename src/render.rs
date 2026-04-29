use anyhow::Result;
use duckdb::types::ValueRef;
use serde_json::{Map, Number, Value};

pub struct QueryResult {
    pub columns: Vec<String>,
    pub rows: Vec<Vec<Cell>>,
}

#[derive(Clone, Debug)]
pub struct Cell {
    pub text: String,
    pub json: Value,
}

#[derive(Copy, Clone, Debug)]
pub enum OutputFormat {
    Table,
    Csv,
    Json,
}

pub fn query(conn: &duckdb::Connection, sql: &str) -> Result<QueryResult> {
    let mut stmt = conn.prepare(sql)?;
    let mut rows = stmt.query([])?;
    let statement = rows
        .as_ref()
        .expect("query should expose statement metadata");
    let columns = statement.column_names();
    let column_count = statement.column_count();
    let mut out = Vec::new();

    while let Some(row) = rows.next()? {
        let mut values = Vec::with_capacity(column_count);
        for index in 0..column_count {
            values.push(cell_from_value_ref(row.get_ref(index)?));
        }
        out.push(values);
    }

    Ok(QueryResult { columns, rows: out })
}

pub fn format_query_result(result: &QueryResult, format: OutputFormat) -> Result<String> {
    match format {
        OutputFormat::Table => Ok(format_table(&result.columns, &result.rows)),
        OutputFormat::Csv => format_csv(result),
        OutputFormat::Json => format_json(result),
    }
}

pub fn format_table(columns: &[String], rows: &[Vec<Cell>]) -> String {
    if columns.is_empty() {
        return "(no columns)\n".to_string();
    }

    let mut widths: Vec<usize> = columns.iter().map(|column| column.len()).collect();
    for row in rows {
        for (index, cell) in row.iter().enumerate() {
            widths[index] = widths[index].max(cell.text.len());
        }
    }

    let mut out = String::new();
    write_table_row(&mut out, columns, &widths);
    out.push('|');
    for width in &widths {
        out.push(' ');
        out.push_str(&"-".repeat(*width));
        out.push(' ');
        out.push('|');
    }
    out.push('\n');
    for row in rows {
        let texts: Vec<&str> = row.iter().map(|cell| cell.text.as_str()).collect();
        write_table_row(&mut out, &texts, &widths);
    }
    out
}

fn write_table_row<T: AsRef<str>>(out: &mut String, cells: &[T], widths: &[usize]) {
    out.push('|');
    for (index, cell) in cells.iter().enumerate() {
        out.push(' ');
        out.push_str(&format!("{:<width$}", cell.as_ref(), width = widths[index]));
        out.push(' ');
        out.push('|');
    }
    out.push('\n');
}

fn format_csv(result: &QueryResult) -> Result<String> {
    let mut writer = csv::Writer::from_writer(Vec::new());
    writer.write_record(&result.columns)?;
    for row in &result.rows {
        writer.write_record(row.iter().map(|cell| cell.text.as_str()))?;
    }
    Ok(String::from_utf8(writer.into_inner()?)?)
}

fn format_json(result: &QueryResult) -> Result<String> {
    let rows: Vec<Value> = result
        .rows
        .iter()
        .map(|row| {
            let mut object = Map::new();
            for (column, cell) in result.columns.iter().zip(row) {
                object.insert(column.clone(), cell.json.clone());
            }
            Value::Object(object)
        })
        .collect();
    Ok(format!("{}\n", serde_json::to_string_pretty(&rows)?))
}

fn cell_from_value_ref(value: ValueRef<'_>) -> Cell {
    match value {
        ValueRef::Null => Cell {
            text: String::new(),
            json: Value::Null,
        },
        ValueRef::Boolean(value) => Cell {
            text: value.to_string(),
            json: Value::Bool(value),
        },
        ValueRef::TinyInt(value) => integer_cell(value),
        ValueRef::SmallInt(value) => integer_cell(value),
        ValueRef::Int(value) => integer_cell(value),
        ValueRef::BigInt(value) => integer_cell(value),
        ValueRef::UTinyInt(value) => unsigned_cell(value),
        ValueRef::USmallInt(value) => unsigned_cell(value),
        ValueRef::UInt(value) => unsigned_cell(value),
        ValueRef::UBigInt(value) => unsigned_cell(value),
        ValueRef::Float(value) => float_cell(value as f64),
        ValueRef::Double(value) => float_cell(value),
        ValueRef::Text(value) => {
            let text = String::from_utf8_lossy(value).to_string();
            Cell {
                json: Value::String(text.clone()),
                text,
            }
        }
        ValueRef::Blob(value) => Cell {
            text: format!("<{} bytes>", value.len()),
            json: Value::String(format!("<{} bytes>", value.len())),
        },
        other => {
            let text = format!("{other:?}");
            Cell {
                json: Value::String(text.clone()),
                text,
            }
        }
    }
}

fn integer_cell<T>(value: T) -> Cell
where
    T: Into<i64> + std::fmt::Display,
{
    Cell {
        text: value.to_string(),
        json: Value::Number(Number::from(value.into())),
    }
}

fn unsigned_cell<T>(value: T) -> Cell
where
    T: Into<u64> + std::fmt::Display,
{
    Cell {
        text: value.to_string(),
        json: Value::Number(Number::from(value.into())),
    }
}

fn float_cell(value: f64) -> Cell {
    Cell {
        text: value.to_string(),
        json: Number::from_f64(value)
            .map(Value::Number)
            .unwrap_or_else(|| Value::String(value.to_string())),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn renders_table_csv_and_json() {
        let result = QueryResult {
            columns: vec!["name".into(), "commits".into()],
            rows: vec![vec![
                Cell {
                    text: "Jane".into(),
                    json: Value::String("Jane".into()),
                },
                Cell {
                    text: "2".into(),
                    json: Value::Number(Number::from(2)),
                },
            ]],
        };

        assert!(
            format_query_result(&result, OutputFormat::Table)
                .unwrap()
                .contains("Jane")
        );
        assert_eq!(
            format_query_result(&result, OutputFormat::Csv).unwrap(),
            "name,commits\nJane,2\n"
        );
        assert!(
            format_query_result(&result, OutputFormat::Json)
                .unwrap()
                .contains("\"commits\": 2")
        );
    }
}
