//! Lower a resolved text contract to Rust syntax. Only host registrations supply Rust paths.
use super::TextContract;

impl TextContract {
    pub(crate) fn rust(&self) -> syn::File {
        let Self {
            id,
            inputs,
            service,
            check,
        } = self;
        let name = &check.name;
        let contains = &check.substring;
        let threshold = check.pass_rate;
        let invoker = &service.invoker;
        let kind = &service.kind;
        let service = &service.name;
        syn::parse_quote! {
            /// The service contract compiled from the two declarations.
            pub struct Contract;

            /// Text inputs in declaration order.
            pub fn inputs() -> ::std::vec::Vec<::std::string::String> {
                ::std::vec![#(::std::string::String::from(#inputs)),*]
            }

            impl ::feotest::service_contract::ServiceContract for Contract {
                type Input = ::std::string::String;
                type Output = ::std::string::String;

                fn id(&self) -> &'static str { #id }
                fn service_name(&self) -> &'static str { #service }
                fn covariates(&self) -> ::std::vec::Vec<::feotest::service_contract::CovariateDeclaration> {
                    use ::feotest::service_contract::{CovariateCategory, CovariateDeclaration};
                    ::std::vec![CovariateDeclaration::new("serviceType", CovariateCategory::Configuration)]
                }
                fn resolve_covariates(&self) -> ::feotest::spec::CovariateProfile {
                    ::feotest::spec::CovariateProfile::builder().put("serviceType", #kind).build()
                }
                fn invoke(&self, input: &::std::string::String, cost: &mut ::feotest::controls::Cost)
                    -> ::std::result::Result<::std::string::String, ::feotest::model::InvokeError> {
                    let invoke: fn(&str, &mut ::feotest::controls::Cost) -> ::std::result::Result<::std::string::String, ::feotest::model::InvokeError> = #invoker;
                    invoke(input, cost)
                }
                fn criteria(&self) -> ::feotest::criteria::Criteria<::std::string::String> {
                    use ::feotest::criteria::{Criteria, Criterion};
                    Criteria::of([Criterion::meeting().pass_rate(#threshold).name(#name)
                        .satisfies("contains", |value: &::std::string::String| {
                            if value.contains(#contains) { ::std::result::Result::Ok(()) } else {
                                ::std::result::Result::Err(::feotest::model::ContractViolation::new("contains", ::std::format!("expected substring {:?}", #contains)))
                            }
                        }).build()])
                }
            }
        }
    }
}
