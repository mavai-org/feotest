//! Lower a checked contract to Rust syntax. Only host registrations supply Rust paths.
use super::CheckedContract;

impl CheckedContract {
    pub(crate) fn rust(&self) -> syn::File {
        let mut source = self.contract_rust(&self.service, None);
        source.items.extend(self.experiments.items(self));
        source
    }

    fn confidence_method(&self) -> Option<syn::ImplItemFn> {
        self.confidence.map(|value| {
            syn::parse_quote!(
                fn test_confidence(&self) -> f64 {#value}
            )
        })
    }

    fn covariate_methods(
        &self,
        service: &crate::bindings::Resolved,
        numeric: Option<&str>,
    ) -> proc_macro2::TokenStream {
        let factor_names = service.factors.iter().map(|(k, _)| k).collect::<Vec<_>>();
        let factor_values = service
            .factors
            .iter()
            .map(|(k, v)| {
                if numeric == Some(k.as_str()) {
                    quote::quote!(self.value.to_string())
                } else {
                    quote::quote!(#v)
                }
            })
            .collect::<Vec<_>>();
        let calibrates = matches!(service.signature, super::inputs::Signature::Exchange);
        let judge_key = format!("judge:{}", service.name);
        let identity = calibrates.then(|| quote::quote!(.put(#judge_key,::feotest::judging::Judge::fingerprint(self.judge.as_ref()))));
        let declaration = calibrates.then(||quote::quote!(CovariateDeclaration::new(#judge_key,CovariateCategory::Configuration),));
        let computed_keys = service
            .covariates
            .iter()
            .map(|(key, _)| key)
            .collect::<Vec<_>>();
        let computed_values = service.covariates.iter().map(|(_, path)| path);
        let assessment = self
            .assessment
            .as_ref()
            .map(|digest| quote::quote!(.put("mavai:assessment/1", #digest)));
        let assessment_decl = self.assessment.as_ref().map(|_| {
            quote::quote!(CovariateDeclaration::new(
                "mavai:assessment/1",
                CovariateCategory::Configuration
            ),)
        });
        let kind = &service.kind;
        let decision = kind == "decision-model";
        let provider = service
            .factors
            .iter()
            .find(|(k, _)| k == "provider")
            .map_or("", |(_, v)| v.as_str());
        let subject_endpoint = decision && !calibrates;
        let endpoint_decl = subject_endpoint.then(|| {
            quote::quote!(CovariateDeclaration::new(
                "endpoint",
                CovariateCategory::Configuration
            ),)
        });
        let endpoint=subject_endpoint.then(|| quote::quote!(.put("endpoint",::feotest::judging::deployment_id(#provider).expect("invalid decision-model deployment"))));
        let (factor_declarations, factor_profile, provenance) = if self.assessment.is_some()
            && !decision
        {
            let record = quote::quote!(fn baseline_factors(&self) -> ::std::collections::BTreeMap<String,String> {
                [("serviceType".to_owned(),#kind.to_owned()), #((#factor_names.to_owned(), #factor_values.to_string())),*].into()
            });
            let decl = self.criteria.choice_judged.then(|| {
                quote::quote!(CovariateDeclaration::new(
                    "serviceType",
                    CovariateCategory::Configuration
                ),)
            });
            let profile = self
                .criteria
                .choice_judged
                .then(|| quote::quote!(.put("serviceType",#kind)));
            (decl, profile, Some(record))
        } else {
            (
                Some(
                    quote::quote!(CovariateDeclaration::new("serviceType",CovariateCategory::Configuration), #(CovariateDeclaration::new(#factor_names,CovariateCategory::Configuration),)*),
                ),
                Some(
                    quote::quote!(.put("serviceType", #kind) #(.put(#factor_names, #factor_values))*),
                ),
                None,
            )
        };
        let binding = (calibrates && decision).then(|| {
            quote::quote!(
                fn subject_decision_binding(
                    &self,
                ) -> Option<(String, ::feotest::service_contract::InputIdentity)> {
                    use ::feotest::judging::Judge;
                    self.judge
                        .decision_binding()
                        .map(|b| (self.judge.name().to_owned(), b))
                }
            )
        });
        quote::quote! { #binding #provenance
                fn covariates(&self) -> ::std::vec::Vec<::feotest::service_contract::CovariateDeclaration> {
                    use ::feotest::service_contract::{CovariateCategory, CovariateDeclaration};
                    ::std::vec![#endpoint_decl #factor_declarations #assessment_decl #declaration #(CovariateDeclaration::new(#computed_keys,CovariateCategory::Configuration)),*]
                }
                fn resolve_covariates(&self) -> ::feotest::spec::CovariateProfile {
                    ::feotest::spec::CovariateProfile::builder()#endpoint #factor_profile #assessment #identity #(.put(#computed_keys,#computed_values()))* .build()
                }
        }
    }
    pub(super) fn contract_rust(
        &self,
        service: &crate::bindings::Resolved,
        numeric: Option<&str>,
    ) -> syn::File {
        let Self {
            id,
            inputs,
            criteria,
            smoke,
            ..
        } = self;
        let confidence = self.confidence_method();
        let latency = &self.latency;
        let judged = criteria.judged();
        let criteria = criteria.rust();
        let super::inputs::Corpus {
            input_type,
            wrapper: input_struct,
            entries: values,
            arguments: call_args,
            parameters,
            key,
            ..
        } = inputs;
        let input_excerpt = self.assessment.as_ref().map(|_|{
            let excerpts=inputs.identities.iter().map(|v|{
                let input=if matches!(service.signature,super::inputs::Signature::Exchange){&v[0]}else{v};
                let text=input.as_str().map_or_else(||super::assessment::encode(input),str::to_owned);
                super::assessment::bounded(&text)
            });
            quote::quote!(fn input_excerpt(&self,input:&#input_type)->Option<&str>{Some([#(#excerpts),*][input.ordinal])})
        });
        let judged_input: Option<syn::ImplItemFn> = judged.then(|| {
            let text:syn::Expr= match (&service.signature, input_struct) {
                (super::inputs::Signature::Text, None) => syn::parse_quote!(input.clone()),
                (super::inputs::Signature::Text, _) => syn::parse_quote!(input.text.clone()),
                _ => syn::parse_quote!(input.judge_text.to_owned()),
            };
            syn::parse_quote!(fn judged_input(&self,input:&#input_type)->Option<String>{Some(#text)})
        });
        let intent: Option<syn::ImplItemFn> = smoke.then(|| {
            syn::parse_quote!(
                fn test_intent(&self) -> ::feotest::statistics::rules::TestIntent {
                    ::feotest::statistics::rules::TestIntent::Smoke
                }
            )
        });
        let binding = ServiceBinding::emit(service, parameters, call_args, numeric.is_some());
        let ServiceBinding {
            structure,
            invoke,
            constructor,
        } = binding;
        let covariates = self.covariate_methods(service, numeric);
        let controls = &service.controls;
        let service = &service.name;
        syn::parse_quote! {
            /// The service contract compiled from the two declarations.
            #structure
            #constructor
            #input_struct

            /// Inputs in declaration order.
            pub fn inputs() -> ::std::vec::Vec<#input_type> {
                ::std::vec![#(#values),*]
            }

            impl ::feotest::service_contract::ServiceContract for Contract {
                type Input = #input_type;
                #input_excerpt
                #key
                #judged_input
                #confidence
                #latency
                #intent
                #controls
                type Output = ::std::string::String;

                fn id(&self) -> &'static str { #id }
                fn service_name(&self) -> &'static str { #service }
                #covariates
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

pub(super) fn latency_method(
    latency: crate::syntax::Latency,
    default: Option<f64>,
) -> syn::ImplItemFn {
    let empirical = latency.empirical.is_some();
    let mut criterion: syn::Expr = if let Some(percentiles) = latency.empirical {
        let names = percentiles
            .iter()
            .map(|p| quote::format_ident!("{}", p.to_ascii_uppercase()));
        syn::parse_quote!(LatencyCriterion::empirical() #(.against_baseline(Percentile::#names))*)
    } else {
        let bounds = [
            ("P50", latency.p50),
            ("P90", latency.p90),
            ("P95", latency.p95),
            ("P99", latency.p99),
        ];
        let ceilings = bounds.into_iter().filter_map(|(name, ms)| {
            let ms = ms?;
            let name = quote::format_ident!("{name}");
            Some(
                quote::quote!(.at_most(Percentile::#name, ::std::time::Duration::from_millis(#ms))),
            )
        });
        syn::parse_quote!(LatencyCriterion::meeting() #(#ceilings)*)
    };
    if let Some(value) = latency.confidence.or(default) {
        criterion = if empirical {
            syn::parse_quote!(#criterion.with_baseline_confidence(#value))
        } else {
            syn::parse_quote!(#criterion.confidence(#value))
        };
    }
    if let Some(origin) = latency.threshold_origin {
        let variant = match origin.as_str() {
            "slo" => quote::format_ident!("Slo"),
            "sla" => quote::format_ident!("Sla"),
            "policy" => quote::format_ident!("Policy"),
            _ => unreachable!("schema-validated origin"),
        };
        criterion = syn::parse_quote!(#criterion.with_threshold_origin(::feotest::model::ThresholdOrigin::#variant));
    }
    if let Some(reference) = latency.contract_ref {
        criterion = syn::parse_quote!(#criterion.with_contract_ref(#reference));
    }
    syn::parse_quote!(fn latency(&self) -> Option<::feotest::latency::LatencyCriterion> {
        use ::feotest::latency::{LatencyCriterion, Percentile};
        Some(#criterion)
    })
}

struct ServiceBinding {
    structure: syn::ItemStruct,
    invoke: syn::Expr,
    constructor: Option<syn::ItemImpl>,
}

impl ServiceBinding {
    fn emit(
        service: &crate::bindings::Resolved,
        parameters: &[syn::Type],
        call_args: &[syn::Expr],
        numeric: bool,
    ) -> Self {
        let value_field = numeric.then(|| quote::quote!(value:f64,));
        let value_init = numeric.then(|| quote::quote!(value,));
        let invoker = &service.path;
        let (structure, invoke): (syn::ItemStruct, syn::Expr) = if matches!(
            service.signature,
            super::inputs::Signature::Exchange
        ) {
            let judge_type = if service.kind == "decision-model" {
                quote::quote!(::feotest::judging::ChoiceJudge)
            } else {
                quote::quote!(::feotest::judging::LanguageModelJudge)
            };
            (
                syn::parse_quote!(
                    pub struct Contract {
                        #value_field judge: ::std::sync::Arc<#judge_type>,
                    }
                ),
                syn::parse_quote!(#invoker(&self.judge,#(#call_args,)*cost)),
            )
        } else if service.arguments.is_some() {
            (
                syn::parse_quote! {
                    pub struct Contract { #value_field invoke: ::std::boxed::Box<dyn Fn(#(#parameters,)* &mut ::feotest::controls::Cost) -> ::std::result::Result<::std::string::String, ::feotest::model::InvokeError> + Send + Sync> }
                },
                syn::parse_quote!((self.invoke)(#(#call_args,)*cost)),
            )
        } else {
            (
                syn::parse_quote!(
                    pub struct Contract;
                ),
                syn::parse_quote!({
                    let invoke: fn(#(#parameters,)* &mut ::feotest::controls::Cost) -> ::std::result::Result<::std::string::String, ::feotest::model::InvokeError> = #invoker;
                    invoke(#(#call_args,)*cost)
                }),
            )
        };
        let constructor: Option<syn::ItemImpl> = service.arguments.as_ref().map(|args| {
            let init: syn::Expr = if matches!(service.signature, super::inputs::Signature::Exchange)
            {
                let [judge] = args.as_slice() else {
                    unreachable!("calibration binds one judge")
                };
                syn::parse_quote!(Self{#value_init judge:#judge})
            } else {
                syn::parse_quote!(Self {#value_init invoke: ::std::boxed::Box::new(#invoker(#(#args),*))})
            };
            syn::parse_quote!(impl Contract {pub fn new(#value_field)->Self{#init}})
        });
        Self {
            structure,
            invoke,
            constructor,
        }
    }
}
