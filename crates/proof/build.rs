/// SQLx builds the migrations in, but only notices changes to those it already has.
fn main() {
    println!("cargo::rerun-if-changed=migrations");
}
