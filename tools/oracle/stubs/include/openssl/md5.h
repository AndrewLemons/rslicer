// OpenSSL's MD5 interface on top of CommonCrypto, so OpenSSL need not be built.
#pragma once
#define COMMON_DIGEST_FOR_OPENSSL
#include <CommonCrypto/CommonDigest.h>
#pragma clang diagnostic ignored "-Wdeprecated-declarations"
