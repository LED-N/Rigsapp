//! Developer-side packaging. This executable and the signing key are never shipped.
#[path = "../publisher.rs"]
mod publisher;
use ed25519_dalek::{Signer, SigningKey};
use rigsapp_core::{
    catalog::Catalog,
    distribution::VERSION,
    storage,
    trusted::{self, MAX_DOCUMENT, Purpose},
};
use rigsapp_release::{
    Result,
    channel::{Channel, LATEST, MODELS},
    ensure,
    package::{self, MAX_PACKAGE, Package, Stamp},
};
use std::path::Path;

fn key() -> Result<SigningKey> {
    let key = publisher::load(false)?;
    ensure(
        trusted::is_publisher(&trusted::hex(key.verifying_key().as_bytes())),
        "publisher mismatch",
    )?;
    Ok(key)
}

fn publish(input: &Path, catalog: &Path, out: &Path) -> Result<()> {
    let signing = key()?;
    let sign = |bytes: &[u8]| signing.sign(bytes).to_bytes();
    let source = Catalog::from_source(&trusted::read_bounded(catalog, MAX_DOCUMENT)?)?;
    let models = trusted::seal(Purpose::Catalog, &source, sign)?;
    let blob = package::build(input, sign)?;
    let metadata = Channel {
        version: VERSION.into(),
        package: Stamp::from_bytes(&blob),
        catalog_revision: source.revision,
        catalog: Stamp::from_bytes(&models),
    };
    let latest = trusted::seal(Purpose::Channel, &metadata, sign)?;
    let channel = Channel::parse(&latest)?;
    channel.check_catalog(&models)?;
    channel.check_package(&blob)?;
    let name = package::filename(VERSION)?;
    // Only the three explicitly public files can reach the channel.
    storage::atomic(&out.join(&name), &blob)?;
    storage::atomic(&out.join(MODELS), &models)?;
    storage::atomic(&out.join(LATEST), &latest)?;
    println!("{name}  {} bytes   SHA256 {}", blob.len(), channel.package.sha256);
    Ok(())
}

fn inspect(base: &Path, extract: Option<&Path>) -> Result<()> {
    let channel = Channel::parse(&trusted::read_bounded(&base.join(LATEST), MAX_DOCUMENT)?)?;
    let models = trusted::read_bounded(&base.join(MODELS), MAX_DOCUMENT)?;
    let bytes = trusted::read_bounded(&base.join(package::filename(&channel.version)?), MAX_PACKAGE)?;
    channel.check_catalog(&models)?;
    channel.check_package(&bytes)?;
    let package = Package::read(&bytes)?;
    if let Some(dir) = extract {
        let destination = package.stage(dir)?;
        ensure(
            package::verify_directory(&destination)? == package.version(),
            "invalid staged version",
        )?;
        println!(
            "Verified new version folder with {} files plus setup and receipt",
            package::FILES.len()
        );
    }
    println!(
        "Verified Rigsapp {} and catalog {} · {} bytes",
        channel.version,
        channel.catalog_revision,
        bytes.len()
    );
    Ok(())
}

fn main() -> Result<()> {
    let args: Vec<_> = std::env::args().skip(1).collect();
    match args.iter().map(String::as_str).collect::<Vec<_>>().as_slice(){
        ["init"]=>{
            let key=publisher::load(true)?;
            let public=trusted::hex(key.verifying_key().as_bytes());
            if trusted::has_publisher() && !trusted::is_publisher(&public){
                return Err("this project already pins a different publisher".into())
            }
            println!("{public}");
        }
        ["spare-key",file]=>{
            let key=publisher::spare(Path::new(file))?;
            println!("{}",trusted::hex(key.verifying_key().as_bytes()));
            println!("Add this line to crates/rigsapp-core/src/publisher.pub, and keep the file away from this PC.");
        }
        ["restore-key",file]=>{
            publisher::restore(Path::new(file))?;
            println!("This account can publish now.");
        }
        ["build",input,catalog,output]=>publish(Path::new(input),Path::new(catalog),Path::new(output))?,
        ["verify",dir]=>inspect(Path::new(dir),None)?,
        ["stage",dir,root]=>inspect(Path::new(dir),Some(Path::new(root)))?,
        ["catalog",file,out]=>{
            let model=Catalog::from_source(&trusted::read_bounded(Path::new(file),MAX_DOCUMENT)?)?;
            let k=key()?;
            let bytes=trusted::seal(Purpose::Catalog,&model,|b|k.sign(b).to_bytes())?;
            Catalog::signed(&bytes)?;
            storage::atomic_new(Path::new(out),&bytes)?;
            println!("Signed catalog revision {}",model.revision);
        }
        _=>return Err("rigsapp-publish init | spare-key <new-file> | restore-key <file> | build <input> <catalog> <output> | verify <output> | stage <output> <empty-root> | catalog <file> <output-file>".into())
    }
    Ok(())
}
