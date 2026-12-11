pub mod brevity {
    pub mod fs {
        pub mod v1 {
            tonic::include_proto!("brevity.fs.v1");
        }
    }
    pub mod machine {
        pub mod v1 {
            tonic::include_proto!("brevity.machine.v1");
        }
    }
}

pub use brevity::fs::v1 as fs;
pub use brevity::machine::v1 as machine;
