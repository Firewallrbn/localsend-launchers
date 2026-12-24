use reqwest::Client;
use rustls::{
    client::danger::{HandshakeSignatureValid, ServerCertVerified, ServerCertVerifier},
    crypto::{aws_lc_rs, verify_tls12_signature, verify_tls13_signature},
    pki_types::{pem::PemObject, CertificateDer, PrivateKeyDer, ServerName, UnixTime},
    ClientConfig, DigitallySignedStruct, Error, SignatureScheme,
};
use sha2::{Digest, Sha256};
use std::{fs, path::Path, process::Command, sync::Arc, time::Duration};

pub fn fingerprint(der: &[u8]) -> String {
    format!("{:X}", Sha256::digest(der))
}

// LocalSend uses self-signed certificates. Discovery observes the certificate,
// then every transfer handshake must match the device selected in the list.
#[derive(Debug)]
struct Peer(Option<String>);

impl ServerCertVerifier for Peer {
    fn verify_server_cert(
        &self,
        cert: &CertificateDer<'_>,
        _: &[CertificateDer<'_>],
        _: &ServerName<'_>,
        _: &[u8],
        _: UnixTime,
    ) -> Result<ServerCertVerified, Error> {
        if let Some(expected) = &self.0 {
            if fingerprint(cert) != *expected {
                return Err(Error::General("Device certificate changed".into()));
            }
        }
        Ok(ServerCertVerified::assertion())
    }

    fn verify_tls12_signature(
        &self,
        msg: &[u8],
        cert: &CertificateDer<'_>,
        sig: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, Error> {
        verify_tls12_signature(
            msg,
            cert,
            sig,
            &aws_lc_rs::default_provider().signature_verification_algorithms,
        )
    }

    fn verify_tls13_signature(
        &self,
        msg: &[u8],
        cert: &CertificateDer<'_>,
        sig: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, Error> {
        verify_tls13_signature(
            msg,
            cert,
            sig,
            &aws_lc_rs::default_provider().signature_verification_algorithms,
        )
    }

    fn supported_verify_schemes(&self) -> Vec<SignatureScheme> {
        aws_lc_rs::default_provider()
            .signature_verification_algorithms
            .supported_schemes()
    }
}

pub fn client(dir: &Path, peer: Option<String>) -> Result<(Client, String), String> {
    fs::create_dir_all(dir).map_err(|e| e.to_string())?;
    let lock = fs::File::create(dir.join("identity.lock")).map_err(|e| e.to_string())?;
    lock.lock().map_err(|e| e.to_string())?;
    let cert = dir.join("client.crt");
    let key = dir.join("client.key");
    if !cert.exists() || !key.exists() {
        let status = Command::new("/usr/bin/openssl")
            .args(["req", "-x509", "-newkey", "rsa:2048", "-keyout"])
            .arg(&key)
            .arg("-out")
            .arg(&cert)
            .args(["-addext", "basicConstraints=critical,CA:FALSE"])
            .args(["-days", "3650", "-nodes", "-subj", "/CN=LocalSendClipboard"])
            .stderr(std::process::Stdio::null())
            .status()
            .map_err(|e| e.to_string())?;
        if !status.success() {
            return Err("Failed to generate client certificate".into());
        }
    }
    let cert = CertificateDer::from_pem_file(cert).map_err(|e| e.to_string())?;
    let key = PrivateKeyDer::from_pem_file(key).map_err(|e| e.to_string())?;
    let fp = fingerprint(&cert);
    let config = ClientConfig::builder_with_provider(Arc::new(aws_lc_rs::default_provider()))
        .with_safe_default_protocol_versions()
        .map_err(|e| e.to_string())?
        .dangerous()
        .with_custom_certificate_verifier(Arc::new(Peer(peer)))
        .with_client_auth_cert(vec![cert], key)
        .map_err(|e| e.to_string())?;
    let client = Client::builder()
        .use_preconfigured_tls(config)
        .tls_info(true)
        .https_only(true)
        .no_proxy()
        .redirect(reqwest::redirect::Policy::none())
        .connect_timeout(Duration::from_secs(2))
        .build()
        .map_err(|e| e.to_string())?;
    Ok((client, fp))
}
