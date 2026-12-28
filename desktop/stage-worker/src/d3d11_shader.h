#pragma once

#if defined(_WIN32)
#include <d3d11.h>
#include <d3dcompiler.h>
#include <wrl/client.h>

#include <string_view>

namespace vibe::d3d11 {

  inline bool compile_hlsl(std::string_view source, const char *entry, const char *profile,
                           Microsoft::WRL::ComPtr<ID3DBlob> &bytecode,
                           const D3D_SHADER_MACRO *defines = nullptr,
                           UINT flags = D3DCOMPILE_OPTIMIZATION_LEVEL3,
                           ID3DBlob **errors = nullptr) {
    return SUCCEEDED(D3DCompile(source.data(), source.size(), nullptr, defines, nullptr, entry,
                                profile, flags, 0, bytecode.ReleaseAndGetAddressOf(), errors));
  }

  inline bool create_compute_shader(ID3D11Device *device, std::string_view source, const char *entry,
                                    Microsoft::WRL::ComPtr<ID3D11ComputeShader> &out,
                                    const char *profile = "cs_5_0",
                                    const D3D_SHADER_MACRO *defines = nullptr,
                                    UINT flags = D3DCOMPILE_OPTIMIZATION_LEVEL3) {
    Microsoft::WRL::ComPtr<ID3DBlob> bytecode;
    return device && compile_hlsl(source, entry, profile, bytecode, defines, flags) && bytecode &&
           SUCCEEDED(device->CreateComputeShader(bytecode->GetBufferPointer(),
                                                 bytecode->GetBufferSize(), nullptr,
                                                 out.ReleaseAndGetAddressOf()));
  }

  inline bool create_vertex_shader(ID3D11Device *device, std::string_view source, const char *entry,
                                   Microsoft::WRL::ComPtr<ID3D11VertexShader> &out,
                                   const char *profile = "vs_5_0",
                                   const D3D_SHADER_MACRO *defines = nullptr,
                                   UINT flags = D3DCOMPILE_OPTIMIZATION_LEVEL3) {
    Microsoft::WRL::ComPtr<ID3DBlob> bytecode;
    return device && compile_hlsl(source, entry, profile, bytecode, defines, flags) && bytecode &&
           SUCCEEDED(device->CreateVertexShader(bytecode->GetBufferPointer(),
                                                bytecode->GetBufferSize(), nullptr,
                                                out.ReleaseAndGetAddressOf()));
  }

  inline bool create_pixel_shader(ID3D11Device *device, std::string_view source, const char *entry,
                                  Microsoft::WRL::ComPtr<ID3D11PixelShader> &out,
                                  const char *profile = "ps_5_0",
                                  const D3D_SHADER_MACRO *defines = nullptr,
                                  UINT flags = D3DCOMPILE_OPTIMIZATION_LEVEL3) {
    Microsoft::WRL::ComPtr<ID3DBlob> bytecode;
    return device && compile_hlsl(source, entry, profile, bytecode, defines, flags) && bytecode &&
           SUCCEEDED(device->CreatePixelShader(bytecode->GetBufferPointer(),
                                               bytecode->GetBufferSize(), nullptr,
                                               out.ReleaseAndGetAddressOf()));
  }

}  // namespace vibe::d3d11
#endif
