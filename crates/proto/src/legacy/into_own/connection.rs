//! Legacy's connection's first frames as Yori's own, each way.

use crate::legacy::{Greeting, Hello, Welcome};

impl From<Hello> for crate::Hello {
    fn from(h: Hello) -> crate::Hello {
        crate::Hello { version: h.version, name: h.name }
    }
}

impl From<crate::Hello> for Hello {
    fn from(h: crate::Hello) -> Hello {
        Hello { version: h.version, name: h.name }
    }
}

impl From<Greeting> for crate::Greeting {
    fn from(g: Greeting) -> crate::Greeting {
        match g {
            Greeting::Welcome(w) => crate::Greeting::Welcome(crate::Welcome {
                client_id: w.client_id,
                role: w.role.into(),
                capabilities: w.capabilities,
            }),
            Greeting::Refused(why) => crate::Greeting::Refused(why),
        }
    }
}

impl From<crate::Greeting> for Greeting {
    fn from(g: crate::Greeting) -> Greeting {
        match g {
            crate::Greeting::Welcome(w) => {
                Greeting::Welcome(Welcome { client_id: w.client_id, role: w.role.into(), capabilities: w.capabilities })
            }
            crate::Greeting::Refused(why) => Greeting::Refused(why),
        }
    }
}
