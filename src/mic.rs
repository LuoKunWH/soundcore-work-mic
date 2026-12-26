//! Which recording device the tray switch treats as the bean or the system mic.

use crate::cable::is_standard_cable_output;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Endpoint {
    pub id: String,
    pub name: String,
}

impl Endpoint {
    pub fn is_bean(&self) -> bool {
        is_standard_cable_output(&self.name)
    }
}

#[derive(Debug, Clone)]
pub struct Mics {
    pub default_id: String,
    pub endpoints: Vec<Endpoint>,
}

impl Mics {
    pub fn bean(&self) -> Option<&Endpoint> {
        let found: Vec<_> = self.endpoints.iter().filter(|item| item.is_bean()).collect();
        if found.len() == 1 {
            Some(found[0])
        } else {
            None
        }
    }

    pub fn current(&self) -> &'static str {
        for item in &self.endpoints {
            if item.id == self.default_id {
                return if item.is_bean() { "bean" } else { "system" };
            }
        }
        ""
    }

    pub fn system(&self, remembered: &str) -> Option<&Endpoint> {
        let others: Vec<_> = self
            .endpoints
            .iter()
            .filter(|item| !item.is_bean())
            .collect();
        for wanted in [remembered, self.default_id.as_str()] {
            if wanted.is_empty() {
                continue;
            }
            for item in &others {
                if item.id == wanted {
                    return Some(*item);
                }
            }
        }
        others.first().copied()
    }

    /// Friendly name of the current default recording device. Display only.
    pub fn default_name(&self) -> String {
        self.endpoints
            .iter()
            .find(|item| item.id == self.default_id)
            .map(|item| item.name.clone())
            .unwrap_or_default()
    }
}
