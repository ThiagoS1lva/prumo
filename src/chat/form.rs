//! Formulário de elicitação MCP (`elicitation/create` em modo `form`): os campos do
//! `requestedSchema`, o estado digitado no cartão e o `content` validado para a resposta.

use serde_json::{Map, Value, json};

use crate::i18n::{Language, sources as i18n};

#[derive(Debug, Clone, PartialEq, Default)]
pub struct Form {
    pub fields: Vec<FormField>,
    /// O usuário tentou enviar com pendências: os erros aparecem junto a cada campo.
    pub attempted: bool,
    /// Pede foco no primeiro campo inválido no próximo quadro (depois de tentar enviar).
    pub focus_invalid: bool,
}

#[derive(Debug, Clone, PartialEq)]
pub struct FormField {
    /// Chave no `content`.
    pub name: String,
    pub title: String,
    pub description: String,
    pub required: bool,
    pub kind: FieldKind,
    /// Texto digitado (texto e número).
    pub text: String,
    /// Caixa marcada (booleano).
    pub checked: bool,
    /// Opções marcadas (escolha única ou múltipla), na ordem de `options`.
    pub selected: Vec<bool>,
}

#[derive(Debug, Clone, PartialEq)]
pub enum FieldKind {
    Text {
        format: Option<String>,
        min_len: Option<u64>,
        max_len: Option<u64>,
    },
    Number {
        integer: bool,
        min: Option<f64>,
        max: Option<f64>,
    },
    Bool,
    /// Opções `(valor, rótulo)`; `multi` aceita várias.
    Choice {
        options: Vec<(String, String)>,
        multi: bool,
    },
}

impl Form {
    /// Lê o `requestedSchema`. Campos de tipo desconhecido viram texto.
    pub fn from_schema(schema: &Value) -> Self {
        let required: Vec<&str> = schema["required"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(Value::as_str)
            .collect();
        let fields = schema["properties"]
            .as_object()
            .into_iter()
            .flatten()
            .map(|(name, prop)| {
                FormField::from_schema(name, prop, required.contains(&name.as_str()))
            })
            .collect();
        Self {
            fields,
            ..Self::default()
        }
    }

    /// Índice do primeiro campo com pendência (vazio obrigatório ou valor inválido).
    pub fn first_invalid(&self, lang: Language) -> Option<usize> {
        self.fields.iter().position(|f| f.error(lang).is_some())
    }

    /// `content` da resposta, ou a primeira pendência para mostrar no cartão.
    pub fn content(&self) -> Result<Value, String> {
        self.content_for(Language::PtBr)
    }

    /// `content` da resposta com mensagens de validação no idioma informado.
    pub fn content_for(&self, lang: Language) -> Result<Value, String> {
        let mut out = Map::new();
        for f in &self.fields {
            if let Some(v) = f.value(lang)? {
                out.insert(f.name.clone(), v);
            } else if f.required {
                return Err(i18n::form_required_field(lang, f.label()));
            }
        }
        Ok(Value::Object(out))
    }
}

impl FormField {
    fn from_schema(name: &str, prop: &Value, required: bool) -> Self {
        let s = |k: &str| prop[k].as_str().map(str::to_string);
        let n = |k: &str| prop[k].as_f64();
        let u = |k: &str| prop[k].as_u64();
        let (kind, options) = match prop["type"].as_str().unwrap_or("string") {
            "boolean" => (FieldKind::Bool, 0),
            "number" | "integer" => (
                FieldKind::Number {
                    integer: prop["type"] == "integer",
                    min: n("minimum"),
                    max: n("maximum"),
                },
                0,
            ),
            "array" => {
                let items = &prop["items"];
                let options = enum_options(items["enum"].as_array(), items["anyOf"].as_array());
                let len = options.len();
                (
                    FieldKind::Choice {
                        options,
                        multi: true,
                    },
                    len,
                )
            }
            _ if prop.get("enum").is_some() || prop.get("oneOf").is_some() => {
                let mut options = enum_options(prop["enum"].as_array(), prop["oneOf"].as_array());
                if let Some(names) = prop["enumNames"].as_array() {
                    for (opt, label) in options.iter_mut().zip(names) {
                        if let Some(label) = label.as_str() {
                            opt.1 = label.to_string();
                        }
                    }
                }
                let len = options.len();
                (
                    FieldKind::Choice {
                        options,
                        multi: false,
                    },
                    len,
                )
            }
            _ => (
                FieldKind::Text {
                    format: s("format"),
                    min_len: u("minLength"),
                    max_len: u("maxLength"),
                },
                0,
            ),
        };
        let mut field = Self {
            name: name.to_string(),
            title: s("title").unwrap_or_default(),
            description: s("description").unwrap_or_default(),
            required,
            kind,
            text: String::new(),
            checked: prop["default"].as_bool().unwrap_or(false),
            selected: vec![false; options],
        };
        field.apply_default(&prop["default"]);
        field
    }

    fn apply_default(&mut self, default: &Value) {
        match (&self.kind, default) {
            (FieldKind::Text { .. }, Value::String(s)) => self.text = s.clone(),
            (FieldKind::Number { .. }, Value::Number(n)) => self.text = n.to_string(),
            (FieldKind::Choice { options, .. }, d) => {
                let wanted: Vec<&str> = match d {
                    Value::String(s) => vec![s.as_str()],
                    Value::Array(a) => a.iter().filter_map(Value::as_str).collect(),
                    _ => Vec::new(),
                };
                for (i, (value, _)) in options.iter().enumerate() {
                    self.selected[i] = wanted.contains(&value.as_str());
                }
            }
            _ => {}
        }
    }

    /// Nome mostrado: o `title` ou a chave.
    pub fn label(&self) -> &str {
        if self.title.is_empty() {
            &self.name
        } else {
            &self.title
        }
    }

    /// Marca a opção `index`; na escolha única desmarca as outras (clicar de novo desmarca).
    pub fn toggle(&mut self, index: usize) {
        let FieldKind::Choice { multi, .. } = self.kind else {
            return;
        };
        if index >= self.selected.len() {
            return;
        }
        if multi {
            self.selected[index] = !self.selected[index];
        } else {
            let on = !self.selected[index];
            self.selected.fill(false);
            self.selected[index] = on;
        }
    }

    /// Pendência do campo para mostrar junto a ele: obrigatório vazio ou valor inválido.
    pub fn error(&self, lang: Language) -> Option<String> {
        match self.value(lang) {
            Err(e) => Some(e),
            Ok(None) if self.required => Some(i18n::form_required_field(lang, self.label())),
            Ok(_) => None,
        }
    }

    /// Valor para o `content`; `None` quando vazio.
    fn value(&self, lang: Language) -> Result<Option<Value>, String> {
        let label = self.label();
        match &self.kind {
            FieldKind::Bool => Ok(Some(json!(self.checked))),
            FieldKind::Text {
                min_len, max_len, ..
            } => {
                let text = self.text.trim();
                if text.is_empty() {
                    return Ok(None);
                }
                let len = text.chars().count() as u64;
                if min_len.is_some_and(|m| len < m) || max_len.is_some_and(|m| len > m) {
                    return Err(i18n::form_length_out_of_range(lang, label));
                }
                Ok(Some(json!(text)))
            }
            FieldKind::Number { integer, min, max } => {
                let text = self.text.trim().replace(',', ".");
                if text.is_empty() {
                    return Ok(None);
                }
                let n: f64 = text
                    .parse()
                    .map_err(|_| i18n::form_must_be_number(lang, label))?;
                if *integer && n.fract() != 0.0 {
                    return Err(i18n::form_must_be_integer(lang, label));
                }
                if min.is_some_and(|m| n < m) || max.is_some_and(|m| n > m) {
                    return Err(i18n::form_number_out_of_range(lang, label));
                }
                Ok(Some(if *integer { json!(n as i64) } else { json!(n) }))
            }
            FieldKind::Choice { options, multi } => {
                let chosen: Vec<&String> = options
                    .iter()
                    .zip(&self.selected)
                    .filter(|(_, on)| **on)
                    .map(|((value, _), _)| value)
                    .collect();
                Ok(match (multi, chosen.as_slice()) {
                    (_, []) => None,
                    (false, [one, ..]) => Some(json!(one)),
                    (true, many) => Some(json!(many)),
                })
            }
        }
    }
}

/// Opções de `enum` (valor = rótulo) ou de `oneOf`/`anyOf` (`const` + `title`).
fn enum_options(plain: Option<&Vec<Value>>, titled: Option<&Vec<Value>>) -> Vec<(String, String)> {
    if let Some(list) = plain {
        return list
            .iter()
            .filter_map(Value::as_str)
            .map(|v| (v.to_string(), v.to_string()))
            .collect();
    }
    titled
        .into_iter()
        .flatten()
        .filter_map(|o| {
            let value = o["const"].as_str()?.to_string();
            let title = o["title"].as_str().unwrap_or(&value).to_string();
            Some((value, title))
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn schema() -> Value {
        json!({
            "type": "object",
            "required": ["nome", "plano"],
            "properties": {
                "nome": {"type": "string", "title": "Nome do projeto", "minLength": 2},
                "replicas": {"type": "integer", "minimum": 1, "maximum": 5, "default": 2},
                "publico": {"type": "boolean", "title": "Público"},
                "plano": {"type": "string", "oneOf": [
                    {"const": "free", "title": "Gratuito"}, {"const": "pro", "title": "Pro"}]},
                "regioes": {"type": "array", "items": {"type": "string", "enum": ["sa", "us", "eu"]},
                            "default": ["sa"]},
            },
        })
    }

    #[test]
    fn le_o_schema_com_tipos_rotulos_e_padroes() {
        let form = Form::from_schema(&schema());
        let by = |n: &str| form.fields.iter().find(|f| f.name == n).unwrap();
        let names: Vec<&str> = form.fields.iter().map(|f| f.name.as_str()).collect();
        assert_eq!(names, ["nome", "replicas", "publico", "plano", "regioes"]);
        assert!(by("nome").required);
        assert_eq!(by("nome").label(), "Nome do projeto");
        assert_eq!(by("replicas").text, "2");
        assert_eq!(by("publico").kind, FieldKind::Bool);
        assert_eq!(
            by("plano").kind,
            FieldKind::Choice {
                options: vec![
                    ("free".into(), "Gratuito".into()),
                    ("pro".into(), "Pro".into())
                ],
                multi: false
            }
        );
        assert_eq!(by("regioes").selected, [true, false, false]);
    }

    #[test]
    fn content_valida_obrigatorios_e_numeros() {
        let mut form = Form::from_schema(&schema());
        let idx = |form: &Form, n: &str| form.fields.iter().position(|f| f.name == n).unwrap();
        assert_eq!(form.content().unwrap_err(), "Preencha \"Nome do projeto\".");
        assert_eq!(form.first_invalid(Language::PtBr), Some(idx(&form, "nome")));
        assert!(
            form.fields[idx(&form, "replicas")]
                .error(Language::En)
                .is_none()
        );
        let nome = idx(&form, "nome");
        form.fields[nome].text = "x".into();
        assert!(form.content().unwrap_err().contains("tamanho"));
        form.fields[nome].text = "loja".into();
        assert_eq!(form.content().unwrap_err(), "Preencha \"plano\".");
        let plano = idx(&form, "plano");
        form.fields[plano].toggle(1);
        let replicas = idx(&form, "replicas");
        form.fields[replicas].text = "2,5".into();
        assert!(form.content().unwrap_err().contains("inteiro"));
        form.fields[replicas].text = "9".into();
        assert!(form.content().unwrap_err().contains("intervalo"));
        form.fields[replicas].text = "3".into();
        let regioes = idx(&form, "regioes");
        form.fields[regioes].toggle(2);
        assert_eq!(form.first_invalid(Language::PtBr), None);
        assert_eq!(
            form.content().unwrap(),
            json!({"nome": "loja", "replicas": 3, "publico": false, "plano": "pro",
                   "regioes": ["sa", "eu"]})
        );
    }
}
