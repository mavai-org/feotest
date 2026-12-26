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
        let invoker = &service.path;
        let factor_names = service.factors.iter().map(|(k, _)| k).collect::<Vec<_>>();
        let factor_values = service.factors.iter().map(|(_, v)| v).collect::<Vec<_>>();
        let (structure, invoke): (syn::ItemStruct, syn::Expr) = if service.arguments.is_some() {
            (
                syn::parse_quote! {
                    pub struct Contract { invoke: ::std::boxed::Box<dyn Fn(&str, &mut ::feotest::controls::Cost) -> ::std::result::Result<::std::string::String, ::feotest::model::InvokeError> + Send + Sync> }
                },
                syn::parse_quote!((self.invoke)(input, cost)),
            )
        } else {
            (
                syn::parse_quote!(
                    pub struct Contract;
                ),
                syn::parse_quote!({
                    let invoke: fn(&str, &mut ::feotest::controls::Cost) -> ::std::result::Result<::std::string::String, ::feotest::model::InvokeError> = #invoker;
                    invoke(input, cost)
                }),
            )
        };
        let constructor: Option<syn::ItemImpl> = service.arguments.as_ref().map(|args| syn::parse_quote! {
            impl Contract {
                pub fn new() -> Self { Self { invoke: ::std::boxed::Box::new(#invoker(#(#args),*)) } }
            }
        });
        let kind = &service.kind;
        let service = &service.name;
        syn::parse_quote! {
            /// The service contract compiled from the two declarations.
            #structure
            #constructor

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
                    ::std::vec![CovariateDeclaration::new("serviceType", CovariateCategory::Configuration), #(CovariateDeclaration::new(#factor_names, CovariateCategory::Configuration)),*]
                }
                fn resolve_covariates(&self) -> ::feotest::spec::CovariateProfile {
                    ::feotest::spec::CovariateProfile::builder().put("serviceType", #kind) #(.put(#factor_names, #factor_values))* .build()
                }
                fn invoke(&self, input: &::std::string::String, cost: &mut ::feotest::controls::Cost)
                    -> ::std::result::Result<::std::string::String, ::feotest::model::InvokeError> {
                    #invoke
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
