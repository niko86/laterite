//! What this build knows before it reads a file: the rule catalogue, the
//! engine's identity, and the bundled standard dictionary.
//!
//! Each accessor reads the same builder the Python, Node and browser surfaces
//! render from, so the answer is the same whichever surface asks.

use laterite_ags4_reference::dict::{AbbreviationShape, AbbreviationsDto};

use super::edition_or_fallback;
use crate::{Error, ErrorKind};

// --- the rule catalogue ---------------------------------------------------

/// One AGS4 rule the engine enforces, from the rule catalogue.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Rule {
    label: String,
    title: String,
    checks: String,
    severity: String,
    fixable: bool,
    observations: Vec<RuleObservation>,
}

impl Rule {
    /// The short rule label (`"10c"`), the form [`Fix::only`](super::Fix::only)
    /// takes.
    #[must_use]
    pub fn rule(&self) -> &str {
        &self.label
    }

    /// The rule's title (`"Character Set"`).
    #[must_use]
    pub fn title(&self) -> &str {
        &self.title
    }

    /// What the rule checks, in plain English, and what a finding means.
    #[must_use]
    pub fn checks(&self) -> &str {
        &self.checks
    }

    /// The tier its findings fall in: `"error"`, `"fyi"`, or `"mixed"` for a
    /// rule that can also report at a lower tier.
    #[must_use]
    pub fn severity(&self) -> &str {
        &self.severity
    }

    /// Whether [`fix`](super::fix) can repair its findings — see
    /// [`fixable_rules`](super::fixable_rules).
    #[must_use]
    pub fn is_fixable(&self) -> bool {
        self.fixable
    }

    /// Where this engine knowingly reads the rule differently from the
    /// published specification or from python-ags4, each cited by its `O-N`
    /// number.
    #[must_use]
    pub fn observations(&self) -> &[RuleObservation] {
        &self.observations
    }
}

/// A documented divergence cited by a [`Rule`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RuleObservation {
    id: String,
    note: String,
}

impl RuleObservation {
    /// Its `O-N` number (`"O-1"`).
    #[must_use]
    pub fn id(&self) -> &str {
        &self.id
    }

    /// What it means for a file being checked.
    #[must_use]
    pub fn note(&self) -> &str {
        &self.note
    }
}

/// The rule catalogue, in rule order — what the Python surface's
/// `list_rules()` returns.
///
/// Read from the engine's own gated catalogue, which a test holds to the rules
/// the engine can emit, so it always describes the rules
/// [`validate`](super::validate) runs.
#[must_use]
pub fn rules() -> Vec<Rule> {
    // Parsed field by field, not deserialised into a derive, to keep `serde`
    // out of this crate's manifest. The JSON is compile-time embedded and
    // gated, so a field read here cannot be missing in a released build.
    let text = laterite_ags4_reference::catalogue::rule_metadata_json();
    let Ok(root) = serde_json::from_str::<serde_json::Value>(text) else {
        return Vec::new();
    };
    let field = |v: &serde_json::Value, key: &str| {
        v.get(key)
            .and_then(serde_json::Value::as_str)
            .unwrap_or_default()
            .to_string()
    };
    root.get("rules")
        .and_then(serde_json::Value::as_array)
        .map(|rules| {
            rules
                .iter()
                .map(|r| Rule {
                    label: field(r, "rule"),
                    title: field(r, "title"),
                    checks: field(r, "checks"),
                    severity: field(r, "severity"),
                    fixable: r
                        .get("fixable")
                        .and_then(serde_json::Value::as_bool)
                        .unwrap_or(false),
                    observations: r
                        .get("observations")
                        .and_then(serde_json::Value::as_array)
                        .map(|obs| {
                            obs.iter()
                                .map(|o| RuleObservation {
                                    id: field(o, "id"),
                                    note: field(o, "note"),
                                })
                                .collect()
                        })
                        .unwrap_or_default(),
                })
                .collect()
        })
        .unwrap_or_default()
}

// --- the engine's identity --------------------------------------------------

/// The validation engine's own version — a semver distinct from this crate's.
///
/// Useful to a person and not an identity: a rule can change without it
/// moving. [`engine_fingerprint`] is the identity.
#[must_use]
pub fn engine_version() -> &'static str {
    laterite_ags4_validator::VERSION
}

/// The identity of the engine that produces verdicts: a build-time digest over
/// every rule source, the dictionary and the rule catalogue.
///
/// Two surfaces reporting the same fingerprint are running the same rules;
/// two reporting the same release number merely shipped together. It is what
/// a certificate stamps, and the right thing to quote in a bug report.
#[must_use]
pub fn engine_fingerprint() -> &'static str {
    laterite_ags4_validator::ENGINE_FINGERPRINT
}

// --- the bundled dictionary ---------------------------------------------------

/// One edition of the bundled standard AGS4 dictionary — see [`dictionary`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Dictionary {
    edition: String,
    groups: Vec<DictionaryGroup>,
}

impl Dictionary {
    /// The edition this is (`"4.1.1"`).
    #[must_use]
    pub fn edition(&self) -> &str {
        &self.edition
    }

    /// Every group the edition defines, sorted by code.
    #[must_use]
    pub fn groups(&self) -> &[DictionaryGroup] {
        &self.groups
    }

    /// One group by code, or `None` when this edition does not define it.
    #[must_use]
    pub fn group(&self, code: &str) -> Option<&DictionaryGroup> {
        self.groups
            .binary_search_by(|g| g.code.as_str().cmp(code))
            .ok()
            .map(|i| &self.groups[i])
    }
}

/// A group in a [`Dictionary`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DictionaryGroup {
    code: String,
    contents: String,
    parent: Option<String>,
    headings: Vec<DictionaryHeading>,
}

impl DictionaryGroup {
    /// The four-letter group code.
    #[must_use]
    pub fn code(&self) -> &str {
        &self.code
    }

    /// What the group holds, as the standard describes it.
    #[must_use]
    pub fn contents(&self) -> &str {
        &self.contents
    }

    /// The parent group's code, or `None` for a group at the root.
    #[must_use]
    pub fn parent(&self) -> Option<&str> {
        self.parent.as_deref()
    }

    /// The group's headings, in dictionary order.
    #[must_use]
    pub fn headings(&self) -> &[DictionaryHeading] {
        &self.headings
    }
}

/// A heading in a [`DictionaryGroup`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DictionaryHeading {
    name: String,
    status: String,
    ags_type: String,
    unit: Option<String>,
    description: String,
}

impl DictionaryHeading {
    /// The heading name (`"LOCA_ID"`).
    #[must_use]
    pub fn name(&self) -> &str {
        &self.name
    }

    /// Its status: `"KEY"`, `"REQUIRED"`, both, or empty.
    #[must_use]
    pub fn status(&self) -> &str {
        &self.status
    }

    /// Its AGS data type (`"ID"`, `"2DP"`, `"PA"`, …).
    #[must_use]
    pub fn ags_type(&self) -> &str {
        &self.ags_type
    }

    /// Its unit, or `None` when the standard gives none.
    #[must_use]
    pub fn unit(&self) -> Option<&str> {
        self.unit.as_deref()
    }

    /// What the heading holds, as the standard describes it.
    #[must_use]
    pub fn description(&self) -> &str {
        &self.description
    }
}

/// The bundled standard dictionary for one edition — what the Python surface's
/// `registry.dictionary()` returns. `None` means the bundled default edition.
///
/// The standard alone: a file's own `DICT` group is not part of it, nor is a
/// custom dictionary.
///
/// # Errors
/// [`ErrorKind::BadDictionary`] for an edition this build does not carry — see
/// [`editions`](super::editions).
pub fn dictionary(edition: Option<&str>) -> Result<Dictionary, Error> {
    let dto = laterite_ags4_reference::dict::dictionary_dto(edition_or_fallback(edition)?);
    Ok(Dictionary {
        edition: dto.ags_edition,
        groups: dto
            .groups
            .into_iter()
            .map(|g| DictionaryGroup {
                code: g.code,
                contents: g.contents,
                parent: g.parent,
                headings: g
                    .headings
                    .into_iter()
                    .map(|h| DictionaryHeading {
                        name: h.name,
                        status: h.status,
                        ags_type: h.ags_type,
                        unit: h.unit,
                        description: h.description,
                    })
                    .collect(),
            })
            .collect(),
    })
}

/// One standard abbreviation — see [`abbreviations`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Abbreviation {
    heading: String,
    code: String,
    description: String,
}

impl Abbreviation {
    /// The `PA` heading the code belongs to (`"SAMP_TYPE"`).
    #[must_use]
    pub fn heading(&self) -> &str {
        &self.heading
    }

    /// The code, exactly as the standard spells it.
    #[must_use]
    pub fn code(&self) -> &str {
        &self.code
    }

    /// What it stands for, in this edition.
    #[must_use]
    pub fn description(&self) -> &str {
        &self.description
    }
}

/// The standard abbreviation list for one edition, ordered by heading then
/// code — what the Python surface's `registry.abbreviations()` returns in its
/// default flat shape. `None` means the bundled default edition.
///
/// It is the list the Rule 16 FYIs judge an `ABBR` group against. Codes are as
/// bundled, case-only pairs included: both are real entries in the standard.
///
/// # Errors
/// [`ErrorKind::BadDictionary`] for an edition this build does not carry.
pub fn abbreviations(edition: Option<&str>) -> Result<Vec<Abbreviation>, Error> {
    let version = edition_or_fallback(edition)?;
    let rows =
        match laterite_ags4_reference::dict::abbreviations_dto(version, AbbreviationShape::Flat) {
            AbbreviationsDto::Flat(rows) => rows,
            // Asked for flat, so never nested; an empty list is the honest answer
            // if the builder ever stopped honouring the shape.
            AbbreviationsDto::Nested(_) => Vec::new(),
        };
    Ok(rows
        .into_iter()
        .map(|a| Abbreviation {
            heading: a.heading,
            code: a.code,
            description: a.description,
        })
        .collect())
}

/// A group's parent chain, from the group to the root: `["SAMP", "LOCA"]`. A
/// root group's chain is itself alone. What the Python surface's
/// `registry.ancestor_chain()` returns.
///
/// Read from the registry of every bundled edition, so a group any edition
/// defines has a chain.
///
/// # Errors
/// [`ErrorKind::InvalidArgument`] for a code no bundled edition defines, so
/// "no parent" and "no such group" are different answers.
pub fn ancestor_chain(code: &str) -> Result<Vec<String>, Error> {
    use laterite_ags4_reference::union::{ancestor_chain, registry};
    let reg = registry();
    if reg.get(code).is_none() {
        return Err(Error::new(
            ErrorKind::InvalidArgument,
            format!("unknown group code `{code}`"),
        ));
    }
    Ok(ancestor_chain(reg, code)
        .into_iter()
        .map(|g| g.code.clone())
        .collect())
}
