/// Declares an enum that mirrors a Thrift `i32` enum and keeps unknown values.
///
/// Generates `from_i32` (unknown values become `Unknown(v)`), `to_i32`, and serde as a
/// plain `i32`, so a value the IDL did not know survives a round trip unchanged.
macro_rules! open_i32_enum {
    (
        $(#[$meta:meta])*
        $vis:vis enum $name:ident {
            $( $(#[$vmeta:meta])* $variant:ident = $value:literal, )*
        }
    ) => {
        $(#[$meta])*
        #[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, serde::Serialize, serde::Deserialize)]
        #[serde(from = "i32", into = "i32")]
        $vis enum $name {
            $( $(#[$vmeta])* $variant, )*
            /// A value this build does not know, kept verbatim.
            Unknown(i32),
        }

        impl $name {
            /// Maps a wire value; values without a named variant become `Unknown`.
            pub const fn from_i32(value: i32) -> Self {
                match value {
                    $( $value => Self::$variant, )*
                    other => Self::Unknown(other),
                }
            }

            /// The wire value.
            pub const fn to_i32(self) -> i32 {
                match self {
                    $( Self::$variant => $value, )*
                    Self::Unknown(other) => other,
                }
            }
        }

        impl From<i32> for $name {
            fn from(value: i32) -> Self {
                Self::from_i32(value)
            }
        }

        impl From<$name> for i32 {
            fn from(value: $name) -> i32 {
                value.to_i32()
            }
        }
    };
}

pub(crate) use open_i32_enum;
