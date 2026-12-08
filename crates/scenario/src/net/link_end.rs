//! One end of a link, named by a machine or by its name.

/// Something that names one end of a link: a machine, or a name.
pub trait LinkEnd {
    /// The end's name.
    fn end_name(&self) -> &str;
}

impl LinkEnd for str {
    fn end_name(&self) -> &str {
        self
    }
}

impl LinkEnd for String {
    fn end_name(&self) -> &str {
        self
    }
}

impl LinkEnd for crate::Machine {
    fn end_name(&self) -> &str {
        self.name()
    }
}

impl<T: LinkEnd + ?Sized> LinkEnd for &T {
    fn end_name(&self) -> &str {
        (**self).end_name()
    }
}
