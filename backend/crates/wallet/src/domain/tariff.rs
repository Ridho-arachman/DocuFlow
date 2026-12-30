//! Credit tariff domain type (PRD §4.1). Pure domain, zero I/O.

use serde::{Deserialize, Serialize};

/// Credit tariff for a single operation code.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Tariff {
    pub operation_code: String,
    pub cost: i64,
    pub platforms: Vec<String>,
    pub active: bool,
}

impl Tariff {
    pub fn new(operation_code: String, cost: i64, platforms: Vec<String>, active: bool) -> Self {
        Self {
            operation_code,
            cost,
            platforms,
            active,
        }
    }

    /// Whether this tariff can be charged right now.
    pub fn is_chargeable(&self) -> bool {
        self.active && self.cost > 0
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tariff_chargeable_when_active_and_cost_positive() {
        let t = Tariff::new("PDF_COMPRESS".to_string(), 3, vec!["web".to_string()], true);
        assert!(t.is_chargeable());
    }

    #[test]
    fn tariff_not_chargeable_when_inactive() {
        let t = Tariff::new("PDF_COMPRESS".to_string(), 3, vec![], false);
        assert!(!t.is_chargeable());
    }

    #[test]
    fn tariff_not_chargeable_when_zero_cost() {
        let t = Tariff::new("IMG_TO_WEBP".to_string(), 0, vec![], true);
        assert!(!t.is_chargeable());
    }
}
