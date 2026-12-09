//! Legacy's roles as Yori's own.

use crate::legacy::Role;

impl From<Role> for crate::Role {
    fn from(role: Role) -> crate::Role {
        match role {
            Role::Viewer => crate::Role::Viewer,
            Role::Editor => crate::Role::Editor,
            Role::Owner => crate::Role::Owner,
        }
    }
}
