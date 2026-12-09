//! The rules every schema meets, compared with nothing: it is proto3, its
//! package names its protocol and major, and each enum's zero is its
//! `…_UNSPECIFIED`.

use prost_reflect::{DescriptorPool, EnumDescriptor, FileDescriptor, Syntax};

use super::package::Package;
use super::{is_schema, schemas};
use crate::breach::{Breach, Rule};

/// The name every enum's zero ends with: the value a reader sees for a
/// field that was never set.
const UNSPECIFIED: &str = "UNSPECIFIED";

/// Every schema that isn't proto3, whose package isn't
/// `yori.<protocol>.m<major>`, and every enum whose zero isn't
/// `…_UNSPECIFIED`.
pub(super) fn check_every_schema(pool: &DescriptorPool) -> Vec<Breach> {
    let files = schemas(pool).flat_map(|file| [syntax_breach(&file), package_breach(&file)]).flatten();
    let zeros = pool.all_enums().filter(|enumeration| is_schema(&enumeration.parent_file())).filter_map(zero_breach);
    files.chain(zeros).collect()
}

/// Proto3 alone has the open enums and the absent fields every reader
/// relies on: no `required`, no closed enum.
fn syntax_breach(file: &FileDescriptor) -> Option<Breach> {
    if file.syntax() == Syntax::Proto3 {
        return None;
    }
    Some(Breach::new(Rule::Syntax, file.name(), "a schema is `syntax = \"proto3\";`"))
}

fn package_breach(file: &FileDescriptor) -> Option<Breach> {
    if Package::parse(file.package_name()).is_some() {
        return None;
    }
    let found = format!("package \"{}\" isn't yori.<protocol>.m<major>", file.package_name());
    Some(Breach::new(Rule::PackageName, file.name(), found))
}

fn zero_breach(enumeration: EnumDescriptor) -> Option<Breach> {
    let found = match enumeration.get_value(0) {
        Some(zero) if zero.name() == UNSPECIFIED || zero.name().ends_with(&format!("_{UNSPECIFIED}")) => return None,
        Some(zero) => format!("its zero is {}, not …_{UNSPECIFIED}", zero.name()),
        None => format!("it has no zero, …_{UNSPECIFIED}"),
    };
    Some(Breach::new(Rule::EnumZeroNotUnspecified, enumeration.full_name(), found))
}
