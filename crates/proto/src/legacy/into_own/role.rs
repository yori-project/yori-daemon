//! Legacy's roles as Yori's own, each way.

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

impl From<crate::Role> for Role {
    fn from(role: crate::Role) -> Role {
        match role {
            crate::Role::Viewer => Role::Viewer,
            crate::Role::Editor => Role::Editor,
            crate::Role::Owner => Role::Owner,
        }
    }
}
