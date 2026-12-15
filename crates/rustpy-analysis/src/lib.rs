//! Python inspections, quick fixes and intentions (roadmap §2.5–2.6).

pub mod file_analysis;
pub mod inspections;
pub mod intentions;
pub mod phase_times;

#[cfg(test)]
mod import_tests;
#[cfg(test)]
mod insight_tests;
#[cfg(test)]
mod narrow_tests;
#[cfg(test)]
mod perf_tests;
