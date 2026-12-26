//! Lower a resolved text contract to Rust syntax. Only host registrations supply Rust paths.
use super::TextContract;

impl TextContract {
    pub(crate) fn rust(&self) -> syn::File {
        let Self {
            id,
            inputs,
            service,
            criteria,
            indexed,
        } = self;
        let criteria = criteria.rust();
        let (input_type, input_struct, values, read): (
            syn::Type,
            Option<syn::ItemStruct>,
            Vec<syn::Expr>,
            syn::Expr,
        ) = if *indexed {
            (syn::parse_quote!(Input),Some(syn::parse_quote!(#[derive(Clone,Debug)] pub struct Input {ordinal:usize,pub text: ::std::string::String})),
            inputs.iter().enumerate().map(|(index,s)|syn::parse_quote!(Input{ordinal:#index,text: ::std::string::String::from(#s)})).collect(),syn::parse_quote!(&input.text))
        } else {
            (
                syn::parse_quote!(::std::string::String),
                None,
                inputs
                    .iter()
                    .map(|s| syn::parse_quote!(::std::string::String::from(#s)))
                    .collect(),
                syn::parse_quote!(input),
            )
        };
        let key: Option<syn::ImplItemFn> = indexed.then(|| {
            syn::parse_quote!(
                fn baseline_input_key(&self, input: &Input) -> Option<String> {
                    Some(input.text.clone())
                }
            )
        });
        let invoker = &service.path;
        let factor_names = service.factors.iter().map(|(k, _)| k).collect::<Vec<_>>();
        let factor_values = service.factors.iter().map(|(_, v)| v).collect::<Vec<_>>();
        let (structure, invoke): (syn::ItemStruct, syn::Expr) = if service.arguments.is_some() {
            (
                syn::parse_quote! {
                    pub struct Contract { invoke: ::std::boxed::Box<dyn Fn(&str, &mut ::feotest::controls::Cost) -> ::std::result::Result<::std::string::String, ::feotest::model::InvokeError> + Send + Sync> }
                },
                syn::parse_quote!((self.invoke)(#read, cost)),
            )
        } else {
            (
                syn::parse_quote!(
                    pub struct Contract;
                ),
                syn::parse_quote!({
                    let invoke: fn(&str, &mut ::feotest::controls::Cost) -> ::std::result::Result<::std::string::String, ::feotest::model::InvokeError> = #invoker;
                    invoke(#read, cost)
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
            #input_struct

            /// Text inputs in declaration order.
            pub fn inputs() -> ::std::vec::Vec<#input_type> {
                ::std::vec![#(#values),*]
            }

            impl ::feotest::service_contract::ServiceContract for Contract {
                type Input = #input_type;
                #key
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
                fn invoke(&self, input: &#input_type, cost: &mut ::feotest::controls::Cost)
                    -> ::std::result::Result<::std::string::String, ::feotest::model::InvokeError> {
                    #invoke
                }
                fn criteria(&self) -> ::feotest::criteria::Criteria<::std::string::String> {
                    #criteria
                }
            }
        }
    }
}
