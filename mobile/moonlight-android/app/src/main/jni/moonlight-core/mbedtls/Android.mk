# Source subset of Mbed TLS 3.6.8, Apache-2.0 option.
# https://github.com/Mbed-TLS/mbedtls/releases/tag/mbedtls-3.6.8
# mbedtls-3.6.8.tar.bz2 SHA-256 bc54b818e87f49c0b3281dd85d24adaede0e63b4e822e3fbd49c005a38b9595b
# The library target uses upstream OBJS_CRYPTO and its third-party objects.
LOCAL_PATH := $(call my-dir)
include $(CLEAR_VARS)
LOCAL_MODULE := vv_mbedcrypto
LOCAL_C_INCLUDES := $(LOCAL_PATH)/include $(LOCAL_PATH)/library \
    $(LOCAL_PATH)/3rdparty/everest/include $(LOCAL_PATH)/3rdparty/everest/include/everest \
    $(LOCAL_PATH)/3rdparty/everest/include/everest/kremlib \
    $(LOCAL_PATH)/3rdparty/p256-m/p256-m/include $(LOCAL_PATH)/3rdparty/p256-m/p256-m/include/p256-m \
    $(LOCAL_PATH)/3rdparty/p256-m/p256-m_driver_interface
LOCAL_EXPORT_C_INCLUDES := $(LOCAL_PATH)/include
LOCAL_CFLAGS := -std=c99 -ffunction-sections -fdata-sections
LOCAL_SRC_FILES := library/aes.c \
    library/aesni.c \
    library/aesce.c \
    library/aria.c \
    library/asn1parse.c \
    library/asn1write.c \
    library/base64.c \
    library/bignum.c \
    library/bignum_core.c \
    library/bignum_mod.c \
    library/bignum_mod_raw.c \
    library/block_cipher.c \
    library/camellia.c \
    library/ccm.c \
    library/chacha20.c \
    library/chachapoly.c \
    library/cipher.c \
    library/cipher_wrap.c \
    library/cmac.c \
    library/constant_time.c \
    library/ctr_drbg.c \
    library/des.c \
    library/dhm.c \
    library/ecdh.c \
    library/ecdsa.c \
    library/ecjpake.c \
    library/ecp.c \
    library/ecp_curves.c \
    library/entropy.c \
    library/entropy_poll.c \
    library/error.c \
    library/gcm.c \
    library/hkdf.c \
    library/hmac_drbg.c \
    library/lmots.c \
    library/lms.c \
    library/md.c \
    library/md5.c \
    library/memory_buffer_alloc.c \
    library/nist_kw.c \
    library/oid.c \
    library/padlock.c \
    library/pem.c \
    library/pk.c \
    library/pk_ecc.c \
    library/pk_wrap.c \
    library/pkcs12.c \
    library/pkcs5.c \
    library/pkparse.c \
    library/pkwrite.c \
    library/platform.c \
    library/platform_util.c \
    library/poly1305.c \
    library/psa_crypto.c \
    library/psa_crypto_aead.c \
    library/psa_crypto_cipher.c \
    library/psa_crypto_client.c \
    library/psa_crypto_driver_wrappers_no_static.c \
    library/psa_crypto_ecp.c \
    library/psa_crypto_ffdh.c \
    library/psa_crypto_hash.c \
    library/psa_crypto_mac.c \
    library/psa_crypto_pake.c \
    library/psa_crypto_random.c \
    library/psa_crypto_rsa.c \
    library/psa_crypto_se.c \
    library/psa_crypto_slot_management.c \
    library/psa_crypto_storage.c \
    library/psa_its_file.c \
    library/psa_util.c \
    library/ripemd160.c \
    library/rsa.c \
    library/rsa_alt_helpers.c \
    library/sha1.c \
    library/sha256.c \
    library/sha512.c \
    library/sha3.c \
    library/threading.c \
    library/timing.c \
    library/version.c \
    library/version_features.c \
    3rdparty/everest/library/everest.c \
    3rdparty/everest/library/x25519.c \
    3rdparty/everest/library/Hacl_Curve25519_joined.c \
    3rdparty/p256-m/p256-m_driver_entrypoints.c \
    3rdparty/p256-m/p256-m/p256-m.c
include $(BUILD_STATIC_LIBRARY)
