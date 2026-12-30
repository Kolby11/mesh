/// Interface plumbing for MESH's module runtime.
///
/// The source of truth is the contract JSON declared in a module's
/// `module.json` (standalone interface module or inline in a backend module)
/// plus the backend module that provides it. This crate hosts the resolved
/// service catalog and the registry-free contract parser. All service interfaces
/// the contract parser. All service interfaces are declared by modules; there
/// are no hardcoded Rust trait adapters.
///
/// # Runtime model
///
/// ```text
///  interface contract module  +  backend module implementation
///                 |                         |
///                 +-----------+-------------+
///                             |
///              ResolvedServiceCatalogHandle
///                             |
///                 frontend / scripting bindings
/// ```
///
/// - An **interface contract** defines methods, events, and capability names.
/// - A **backend module** provides an implementation of that contract.
/// - A **frontend module** consumes the interface through runtime bindings.
/// - The **resolved service catalog** binds compatible contracts and providers
///   for one graph generation.
pub mod compatibility;
pub mod contract;
pub mod descriptor;
pub mod generator;
pub mod interface;

pub use compatibility::{
    BidirectionalContractDiff, CompatibilityClass, CompatibilityClassification, ContractChange,
    ContractDiff, diff_contracts, diff_contracts_bidirectional,
};
pub use contract::{
    BaseType, CommandCoalescing, CompiledBehavioralMetadata, CompiledContract, CompiledEventSchema,
    CompiledFeature, CompiledField, CompiledMethodBehavior, CompiledMethodSchema,
    CompiledOperationPolicy, CompiledSchemas, CompiledStateField, CompiledTypeSchema,
    ContractCapabilities, ContractError, ContractFeature, ContractStateField,
    DeclarationProvenance, FeatureNegotiation, InterfaceArgument, InterfaceContract,
    InterfaceEvent, InterfaceMethod, InterfaceTypeDef, RUNTIME_METADATA_STATE_FIELDS, StateBinding,
    PROXY_NAMESPACE_MEMBERS, SUPPORTS_MEMBER, TypeExpr, compile_interface_contract, contract_type_errors, json_type_name,
    negotiate_features, parse_compiled_contract, parse_compiled_contract_with_provenance,
    parse_contract_version, parse_interface_contract, parse_method_signature, parse_version_req,
};
pub use descriptor::{CONTRACT_DESCRIPTOR_REVISION, ContractDescriptor};
pub use generator::{
    GeneratedContractArtifacts, generate_contract_artifacts, generate_contract_documentation,
    generate_luau_consumer_types, generate_luau_mock, generate_luau_provider_stub,
    generate_rust_bindings, generate_typescript_types, luau_type_of, TYPESCRIPT_PRELUDE,
};
pub use interface::{
    InterfaceCatalog, InterfaceCatalogBuilder, InterfaceProvider, InterfaceResolution,
    ResolvedServiceBinding, ResolvedServiceCatalog, ResolvedServiceCatalogHandle,
    canonical_interface_name, canonical_interface_name_cow, canonical_interface_name_owned,
    service_name_from_interface, service_name_from_interface_cow,
};

#[cfg(test)]
pub(crate) mod test_alloc {
    //! Counts this thread's heap allocations, for the workload tests.
    use std::alloc::{GlobalAlloc, Layout, System};
    use std::cell::Cell;

    thread_local! {
        static ALLOCATIONS: Cell<u64> = const { Cell::new(0) };
    }

    struct Counting;

    // SAFETY: every request is forwarded unchanged to the system allocator.
    unsafe impl GlobalAlloc for Counting {
        unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
            let _ = ALLOCATIONS.try_with(|count| count.set(count.get() + 1));
            unsafe { System.alloc(layout) }
        }

        unsafe fn dealloc(&self, pointer: *mut u8, layout: Layout) {
            unsafe { System.dealloc(pointer, layout) }
        }

        unsafe fn realloc(&self, pointer: *mut u8, layout: Layout, size: usize) -> *mut u8 {
            let _ = ALLOCATIONS.try_with(|count| count.set(count.get() + 1));
            unsafe { System.realloc(pointer, layout, size) }
        }
    }

    #[global_allocator]
    static ALLOCATOR: Counting = Counting;

    pub(crate) fn allocations() -> u64 {
        ALLOCATIONS.with(Cell::get)
    }
}
