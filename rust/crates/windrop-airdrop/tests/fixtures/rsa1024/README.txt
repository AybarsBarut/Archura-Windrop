iOS 15 AirDrop peer fixture for identity.rs tests (#555)
=======================================================

A self-signed certificate with a 1024-bit RSA key, like the one an iPhone on
iOS 15.8.3 presents, plus CertificateVerify-shaped messages signed under the
RSA schemes such a peer can choose. No private key is kept here.

Generated once with OpenSSL 3 (Git for Windows):

    openssl genpkey -algorithm RSA -pkeyopt rsa_keygen_bits:1024 -out key.pem
    openssl req -new -x509 -key key.pem -sha1 \
        -subj "/CN=Root CA/O=Apple Inc." -days 3650 -out cert.pem
    openssl x509 -in cert.pem -outform der -out cert.der

message.bin is the content of a TLS 1.3 server CertificateVerify:
64 spaces, "TLS 1.3, server CertificateVerify", a NUL, then 32 bytes of 0x5A
standing in for the transcript hash.

    openssl dgst -sha256 -sigopt rsa_padding_mode:pss -sigopt rsa_pss_saltlen:32 \
        -sign key.pem -out pss-sha256.sig message.bin
    openssl dgst -sha384 -sigopt rsa_padding_mode:pss -sigopt rsa_pss_saltlen:48 \
        -sign key.pem -out pss-sha384.sig message.bin
    openssl dgst -sha256 -sign key.pem -out pkcs1-sha256.sig message.bin
    openssl dgst -sha384 -sign key.pem -out pkcs1-sha384.sig message.bin
    openssl dgst -sha512 -sign key.pem -out pkcs1-sha512.sig message.bin

PSS with SHA-512 and a 64-byte salt does not fit a 1024-bit modulus, so there is
no pss-sha512.sig.
