//! Developer-side packaging. This executable is never shipped, nor the key that signed the releases
//! up to 0.1.2.
#[path = "../publisher.rs"]
mod publisher;
use ed25519_dalek::{Signer, SigningKey};
use rigsapp_core::{
    catalog::Catalog,
    distribution::{self, VERSION},
    storage,
    trusted::{self, MAX_DOCUMENT, Purpose, Sign},
};
use rigsapp_release::{
    Result,
    channel::{Channel, LATEST, MODELS, SIGNED_LATEST, SIGNED_MODELS},
    ensure,
    package::{self, MAX_PACKAGE, Package, Stamp},
};
use std::path::Path;

fn key() -> Result<SigningKey> {
    let key = publisher::load()?;
    ensure(
        trusted::is_publisher(&trusted::hex(key.verifying_key().as_bytes())),
        "publisher mismatch",
    )?;
    Ok(key)
}

/// The manifest `latest` and the list of models `models` of a release whose setup is `blob`.
fn describe(out: &Path, source: &Catalog, blob: &[u8], (latest, models): (&str, &str), sign: Sign<'_>) -> Result<()> {
    let list = trusted::seal(Purpose::Catalog, source, sign)?;
    let metadata = Channel {
        version: VERSION.into(),
        package: Stamp::from_bytes(blob),
        catalog_revision: source.revision,
        catalog: Stamp::from_bytes(&list),
    };
    storage::atomic(&out.join(models), &list)?;
    storage::atomic(&out.join(latest), &trusted::seal(Purpose::Channel, &metadata, sign)?)?;
    Ok(())
}

/// `signed`: for 0.1.2 alone, which the versions before it must accept.
fn publish(input: &Path, catalog: &Path, out: &Path, signed: bool) -> Result<()> {
    let signing = signed.then(key).transpose()?;
    let sign = signing
        .as_ref()
        .map(|signing| |bytes: &[u8]| signing.sign(bytes).to_bytes());
    let sign: Sign<'_> = sign.as_ref().map(|sign| sign as &dyn Fn(&[u8]) -> [u8; 64]);
    let source = Catalog::from_source(&trusted::read_bounded(catalog, MAX_DOCUMENT)?)?;
    let blob = package::build(input, sign)?;
    let name = package::filename(VERSION)?;
    // Only these explicitly public files can reach the channel.
    storage::atomic(&out.join(&name), &blob)?;
    describe(out, &source, &blob, (LATEST, MODELS), None)?;
    if signed {
        describe(out, &source, &blob, (SIGNED_LATEST, SIGNED_MODELS), sign)?;
    }
    println!("{name}  {} bytes   SHA256 {}", blob.len(), trusted::digest(&blob));
    Ok(())
}

/// One manifest of the folder and the files it names: its version and its setup.
fn read(base: &Path, latest: &str, models: &str) -> Result<(Channel, Vec<u8>)> {
    let channel = Channel::parse(&trusted::read_bounded(&base.join(latest), MAX_DOCUMENT)?)?;
    channel.check_catalog(&trusted::read_bounded(&base.join(models), MAX_DOCUMENT)?)?;
    let bytes = trusted::read_bounded(&base.join(package::filename(&channel.version)?), MAX_PACKAGE)?;
    channel.check_package(&bytes)?;
    Ok((channel, bytes))
}

fn inspect(base: &Path, extract: Option<&Path>) -> Result<()> {
    // What the versions before 0.1.2 find: something they accept, and that reads what follows.
    let (before, bytes) = read(base, SIGNED_LATEST, SIGNED_MODELS)?;
    let signed = [SIGNED_LATEST, SIGNED_MODELS]
        .into_iter()
        .map(|name| {
            Ok(trusted::is_signed(&trusted::read_bounded(
                &base.join(name),
                MAX_DOCUMENT,
            )?))
        })
        .collect::<Result<Vec<_>>>()?;
    ensure(
        signed == [true, true]
            && Package::read(&bytes)?.is_signed()
            && distribution::version(&before.version)? >= distribution::version("0.1.2")?,
        "the versions before 0.1.2 would find no update they accept",
    )?;
    let (channel, bytes) = read(base, LATEST, MODELS)?;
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
        "Verified Rigsapp {} and catalog {} · {} bytes, and signed {} for the versions before 0.1.2",
        channel.version,
        channel.catalog_revision,
        bytes.len(),
        before.version
    );
    Ok(())
}

fn main() -> Result<()> {
    let args: Vec<_> = std::env::args().skip(1).collect();
    match args.iter().map(String::as_str).collect::<Vec<_>>().as_slice(){
        ["build",input,catalog,output]=>publish(Path::new(input),Path::new(catalog),Path::new(output),false)?,
        ["build",input,catalog,output,"--signed"]=>publish(Path::new(input),Path::new(catalog),Path::new(output),true)?,
        ["verify",dir]=>inspect(Path::new(dir),None)?,
        ["stage",dir,root]=>inspect(Path::new(dir),Some(Path::new(root)))?,
        _=>return Err("rigsapp-publish build <input> <catalog> <output> [--signed] | verify <output> | stage <output> <empty-root>".into())
    }
    Ok(())
}
