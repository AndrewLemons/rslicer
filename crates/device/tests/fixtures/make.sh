#!/bin/sh
# Certificates for the in-process test servers. They protect nothing, so their keys are public on purpose.
set -eu
cd "$(dirname "$0")"
days=36500
openssl ecparam -name prime256v1 -genkey -noout | openssl pkcs8 -topk8 -nocrypt -out ca.key
openssl req -x509 -new -key ca.key -days $days -subj "/CN=rslicer test authority" -out ca.crt
openssl ecparam -name prime256v1 -genkey -noout | openssl pkcs8 -topk8 -nocrypt -out signed.key
openssl req -new -key signed.key -subj "/CN=signed" -out signed.csr
printf 'subjectAltName=IP:127.0.0.1\nbasicConstraints=CA:FALSE\n' > signed.ext
openssl x509 -req -in signed.csr -CA ca.crt -CAkey ca.key -CAcreateserial -days $days -extfile signed.ext -out signed.crt
openssl ecparam -name prime256v1 -genkey -noout | openssl pkcs8 -topk8 -nocrypt -out printer.key
openssl req -x509 -new -key printer.key -days $days -subj "/CN=01S00A000000000" -out printer.crt
# Some printers present X.509 version 1 certificates with RSA keys. (-x509v1 needs OpenSSL 3.4.)
openssl genpkey -algorithm RSA -pkeyopt rsa_keygen_bits:2048 -out v1.key
openssl req -x509v1 -new -key v1.key -days $days -subj "/CN=01P00A000000000" -out v1.crt
rm -f ./*.csr ./*.ext ./*.srl ca.key
