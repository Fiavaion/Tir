// SPDX-License-Identifier: MIT OR Apache-2.0
// Copyright (c) Tír contributors.
//
// C++ port of tir_import.py's landscape material code (ensure_material, parse_material, material_sig,
// import_material_texture, build_base_material, set_student_params, instance_name, ensure_base_material,
// adopt_old_instance, ensure_landscape_material, choose_material). Asset paths, parameter names, groups, metadata
// tags, graph and messages are the Python bridge's, so a project can switch between the two.
#include "TirMaterials.h"

#include "AssetToolsModule.h"
#include "Dom/JsonValue.h"
#include "EditorAssetLibrary.h"
#include "Engine/Texture2D.h"
#include "Factories/MaterialFactoryNew.h"
#include "Factories/MaterialInstanceConstantFactoryNew.h"
#include "HAL/FileManager.h"
#include "IAssetTools.h"
#include "ImageCore.h"
#include "Landscape.h"
#include "MaterialEditingLibrary.h"
#include "Materials/Material.h"
#include "Materials/MaterialExpressionAbs.h"
#include "Materials/MaterialExpressionAdd.h"
#include "Materials/MaterialExpressionAppendVector.h"
#include "Materials/MaterialExpressionCameraPositionWS.h"
#include "Materials/MaterialExpressionComponentMask.h"
#include "Materials/MaterialExpressionConstant.h"
#include "Materials/MaterialExpressionConstant3Vector.h"
#include "Materials/MaterialExpressionDistance.h"
#include "Materials/MaterialExpressionDivide.h"
#include "Materials/MaterialExpressionDotProduct.h"
#include "Materials/MaterialExpressionLandscapeLayerBlend.h"
#include "Materials/MaterialExpressionLandscapeLayerCoords.h"
#include "Materials/MaterialExpressionLandscapeLayerSample.h"
#include "Materials/MaterialExpressionLinearInterpolate.h"
#include "Materials/MaterialExpressionMax.h"
#include "Materials/MaterialExpressionMultiply.h"
#include "Materials/MaterialExpressionNoise.h"
#include "Materials/MaterialExpressionOneMinus.h"
#include "Materials/MaterialExpressionPower.h"
#include "Materials/MaterialExpressionSaturate.h"
#include "Materials/MaterialExpressionScalarParameter.h"
#include "Materials/MaterialExpressionSubtract.h"
#include "Materials/MaterialExpressionTextureObjectParameter.h"
#include "Materials/MaterialExpressionTextureSample.h"
#include "Materials/MaterialExpressionUtils.h"
#include "Materials/MaterialExpressionVectorParameter.h"
#include "Materials/MaterialExpressionVertexNormalWS.h"
#include "Materials/MaterialExpressionWorldPosition.h"
#include "Materials/MaterialInstanceConstant.h"
#include "Materials/MaterialInterface.h"
#include "Misc/Paths.h"
#include "Policies/CondensedJsonPrintPolicy.h"
#include "Serialization/JsonReader.h"
#include "Serialization/JsonSerializer.h"
#include "Serialization/JsonWriter.h"
#include "TirSetup.h"

namespace TirBridge
{
	// ------------------------------------------------------------------------------------- constants (tir_import)

	static const TCHAR* MaterialPath = TEXT("/Game/Tir/M_TirLayers");
	static const TCHAR* TirRoot = TEXT("/Game/Tir/");
	static const TCHAR* MatDir = TEXT("/Game/Tir/Materials");
	static const TCHAR* TexDir = TEXT("/Game/Tir/Materials/Textures");
	// Bump when the base material's graph changes, so existing projects get a new base, not a stale one.
	// 3: triplanar layers, a second larger tiling blended in with distance, macro colour variation.
	// 4: roughness through "<L> Roughness Channel" (ORM maps), height maps, height centred on "<L> Height Centre".
	static constexpr int32 GraphVersion = 4;
	// Each layer's far tiling, as a multiple of its tiling.
	static constexpr double FarTilingFactor = 8.0;
	// Material-wide parameters (group "Tir Distance"), in Unreal metres, with Tír's defaults.
	struct FDistanceParam
	{
		const TCHAR* Name;
		double Value;
	};
	static const FDistanceParam DistanceParams[] = {
		{TEXT("Far Start (m)"), 15.0},
		{TEXT("Far End (m)"), 90.0},
		{TEXT("Macro Size (m)"), 120.0},
		{TEXT("Macro Strength"), 0.25},
	};
	static constexpr double TriplanarPower = 4.0;
	static constexpr int32 MaxMaterialLayers = 8;
	static const TCHAR* QuadParam = TEXT("Tir Quad Size (m)");
	static const TCHAR* SentTag = TEXT("TirSent");
	static constexpr double MinTilingM = 0.05;

	// Tír's surface layers and their preview colours (sRGB) for the simple material.
	struct FLayerColour
	{
		const TCHAR* Name;
		double Rgb[3];
	};
	static const FLayerColour LayerColours[] = {
		{TEXT("Grass"), {0.22, 0.36, 0.12}},
		{TEXT("Soil"), {0.40, 0.41, 0.19}},
		{TEXT("Scree"), {0.47, 0.44, 0.38}},
		{TEXT("Rock"), {0.34, 0.31, 0.28}},
		{TEXT("Riverbed"), {0.18, 0.22, 0.14}},
		{TEXT("Snow"), {0.85, 0.87, 0.92}},
		{TEXT("Sand"), {0.80, 0.72, 0.56}},
	};

	// Texture roles, in tir_import's order: albedo, normal, roughness, height.
	static constexpr int32 NumRoles = 4;
	static constexpr int32 HeightRole = 3;
	static const TCHAR* RoleNames[NumRoles] = {TEXT("albedo"), TEXT("normal"), TEXT("roughness"), TEXT("height")};
	// Texture asset suffix per role (ROLE_SUFFIX).
	static const TCHAR* RoleSuffix[NumRoles] = {TEXT("C"), TEXT("N"), TEXT("R"), TEXT("H")};
	// texture_param_name: the roughness texture is "<L> Roughness Map"; "<L> Roughness" is the scalar that scales it.
	static const TCHAR* RoleParam[NumRoles] = {TEXT("Albedo"), TEXT("Normal"), TEXT("Roughness Map"), TEXT("Height Map")};
	static const EMaterialSamplerType RoleSampler[NumRoles] = {SAMPLERTYPE_Color, SAMPLERTYPE_Normal, SAMPLERTYPE_Masks, SAMPLERTYPE_Masks};
	// Rec. 709 luminance of a linear colour, as the graph's height blend computes it.
	static const double LumWeights[3] = {0.2126, 0.7152, 0.0722};
	// Metadata tag on the instance caching each layer's height centre: "<texture path>|<source id>|<role>|<value>".
	static const TCHAR* CentreTag = TEXT("TirHeightCentre");
	// Metadata tag on the instance with the last push's material spec and folder, for Apply to level:
	// {"folder": "<push folder>", "material": <ue.material as the sidecar has it>}.
	static const TCHAR* LastPushTag = TEXT("TirLastPush");

	// ------------------------------------------------------------------------------------------ the parsed spec

	struct FMatLayer
	{
		FString Name;
		bool bHas[NumRoles] = {false, false, false, false};
		/** Resolved file in the push folder and texture asset name (T_<stem>_<C|N|R|H>), per role. */
		FString File[NumRoles];
		FString Asset[NumRoles];
		UTexture2D* Texture[NumRoles] = {nullptr, nullptr, nullptr, nullptr};
		/** How each role's texture is sampled: Tír's own textures as RoleSampler, a slot's as its texture needs. */
		EMaterialSamplerType Sampler[NumRoles] = {RoleSampler[0], RoleSampler[1], RoleSampler[2], RoleSampler[3]};
		/** "r", or "g" for an ORM map whose green channel is roughness. */
		FString RoughChannel = TEXT("r");
		/** The checked slot material the textures come from; empty for the push's own textures. */
		FString SlotPath;
		/** The mean of the texture the height blend reads (colour luminance, or the height map), 0.5 without one. */
		double HeightCentre = 0.5;
		double TilingM = 4.0;
		double Tint[3] = {1.0, 1.0, 1.0};
		double RoughnessScale = 1.0;
		FString Blend = TEXT("weight");
		double Sharpness = 0.5;
		double Fallback[3] = {0.5, 0.5, 0.5};
		bool bTriplanar = false;

		bool IsHeight() const { return Blend == TEXT("height"); }
		/** The base material samples this role: a height map only for a height-blend layer. */
		bool Uses(int32 Role) const { return bHas[Role] && (Role != HeightRole || IsHeight()); }
	};

	struct FMatSpec
	{
		FString NormalConvention = TEXT("directx");
		TArray<FMatLayer> Layers;
	};

	// ------------------------------------------------------------------------------------------- Python's repr

	static FString PyReprText(const FString& S)
	{
		const bool bDouble = S.Contains(TEXT("'")) && !S.Contains(TEXT("\""));
		const TCHAR Quote = bDouble ? TEXT('"') : TEXT('\'');
		FString Out;
		Out.AppendChar(Quote);
		for (TCHAR C : S)
		{
			if (C == TEXT('\\'))
			{
				Out += TEXT("\\\\");
			}
			else if (C == Quote)
			{
				Out.AppendChar(TEXT('\\'));
				Out.AppendChar(C);
			}
			else if (C == TEXT('\n'))
			{
				Out += TEXT("\\n");
			}
			else if (C == TEXT('\r'))
			{
				Out += TEXT("\\r");
			}
			else if (C == TEXT('\t'))
			{
				Out += TEXT("\\t");
			}
			else if (C < 0x20 || C == 0x7f)
			{
				Out += FString::Printf(TEXT("\\x%02x"), static_cast<uint32>(C));
			}
			else
			{
				Out.AppendChar(C);
			}
		}
		Out.AppendChar(Quote);
		return Out;
	}

	/**
	 * Whether json.loads would give an int for this number: from its text when the sidecar was read keeping number
	 * text (no ".", "e" or "E"), else whole numbers count when `bWholeAsInt`.
	 */
	static bool JsonInt(const TSharedPtr<FJsonValue>& V, bool bWholeAsInt)
	{
		if (!V.IsValid() || V->Type != EJson::Number || !FMath::IsFinite(V->AsNumber()))
		{
			return false;
		}
		FString Text;
		if (V->TryGetString(Text) && !Text.IsEmpty())
		{
			return !Text.Contains(TEXT(".")) && !Text.Contains(TEXT("e"), ESearchCase::IgnoreCase);
		}
		const double N = V->AsNumber();
		return bWholeAsInt && N == FMath::RoundToDouble(N);
	}

	/**
	 * Python's repr() of a JSON value as json.loads gives it: an int when the number's text has no fraction or
	 * exponent (or, without the text, when `bWholeAsInt` and it is whole), else a float.
	 */
	static FString PyReprJson(const TSharedPtr<FJsonValue>& V, bool bWholeAsInt = false)
	{
		if (!V.IsValid() || V->Type == EJson::None || V->Type == EJson::Null)
		{
			return TEXT("None");
		}
		switch (V->Type)
		{
		case EJson::Boolean:
			return V->AsBool() ? TEXT("True") : TEXT("False");
		case EJson::Number:
		{
			const double N = V->AsNumber();
			if (JsonInt(V, bWholeAsInt) && FMath::Abs(N) < 9.0e18)
			{
				return FString::Printf(TEXT("%lld"), static_cast<long long>(N));
			}
			return PyRepr(N);
		}
		case EJson::String:
			return PyReprText(V->AsString());
		case EJson::Array:
		{
			TArray<FString> Parts;
			for (const TSharedPtr<FJsonValue>& Item : V->AsArray())
			{
				Parts.Add(PyReprJson(Item, bWholeAsInt));
			}
			return TEXT("[") + FString::Join(Parts, TEXT(", ")) + TEXT("]");
		}
		case EJson::Object:
		{
			TArray<FString> Parts;
			for (const TPair<FString, TSharedPtr<FJsonValue>>& Pair : V->AsObject()->Values)
			{
				Parts.Add(PyReprText(Pair.Key) + TEXT(": ") + PyReprJson(Pair.Value, bWholeAsInt));
			}
			return TEXT("{") + FString::Join(Parts, TEXT(", ")) + TEXT("}");
		}
		default:
			return TEXT("None");
		}
	}

	/** A field of a JSON object, null-as-missing like dict.get (null in JSON is None in Python). */
	static TSharedPtr<FJsonValue> Field(const TSharedPtr<FJsonObject>& O, const TCHAR* Key)
	{
		TSharedPtr<FJsonValue> V = O->TryGetField(Key);
		return V.IsValid() && V->Type != EJson::Null && V->Type != EJson::None ? V : nullptr;
	}

	// ------------------------------------------------------------------------------------------- parse_material

	/** tir_import._number. */
	static bool PyNumber(const TSharedPtr<FJsonValue>& V, const FString& What, double Lo, double Hi, double& Out, FString& Error)
	{
		if (!V.IsValid() || V->Type != EJson::Number || !FMath::IsFinite(V->AsNumber()))
		{
			Error = FString::Printf(TEXT("%s must be a finite number, got %s"), *What, *PyReprJson(V));
			return false;
		}
		Out = V->AsNumber();
		if (Out < Lo || Out > Hi)
		{
			Error = FString::Printf(TEXT("%s = %s is out of range"), *What, *PyG(Out));
			return false;
		}
		return true;
	}

	/** tir_import._rgb. */
	static bool PyRgb(const TSharedPtr<FJsonValue>& V, const FString& What, double Out[3], FString& Error)
	{
		if (!V.IsValid() || V->Type != EJson::Array || V->AsArray().Num() != 3)
		{
			Error = FString::Printf(TEXT("%s must be three numbers, got %s"), *What, *PyReprJson(V));
			return false;
		}
		const TArray<TSharedPtr<FJsonValue>>& Items = V->AsArray();
		for (int32 I = 0; I < 3; ++I)
		{
			if (!PyNumber(Items[I], What, 0.0, 64.0, Out[I], Error))
			{
				return false;
			}
		}
		return true;
	}

	/** os.path.splitext: leading dots belong to the stem. */
	static void SplitExt(const FString& F, FString& Stem, FString& Ext)
	{
		int32 Dot = INDEX_NONE;
		F.FindLastChar(TEXT('.'), Dot);
		int32 FirstNonDot = 0;
		while (FirstNonDot < F.Len() && F[FirstNonDot] == TEXT('.'))
		{
			++FirstNonDot;
		}
		if (Dot == INDEX_NONE || Dot < FirstNonDot)
		{
			Stem = F;
			Ext.Reset();
			return;
		}
		Stem = F.Left(Dot);
		Ext = F.Mid(Dot);
	}

	/** f is a plain file name: os.path.basename(f) == f with no separators (Windows: no drive either). */
	static bool PlainFileName(const FString& F)
	{
		if (F.Contains(TEXT("/")) || F.Contains(TEXT("\\")))
		{
			return false;
		}
#if PLATFORM_WINDOWS
		if (F.Len() >= 2 && F[1] == TEXT(':'))
		{
			return false;
		}
#endif
		return true;
	}

	/**
	 * Validate the sidecar's ue.material (untrusted input), with texture paths resolved inside the push folder
	 * (tir_import.parse_material). False with the ValueError's message. Without `bRequireFiles` (Apply to level, whose
	 * push folder may be pruned) a texture file need not exist: the caller falls back to its imported asset.
	 */
	static bool ParseMaterial(const TSharedPtr<FJsonValue>& Raw, const FString& Folder, FMatSpec& Spec, FString& Error, bool bRequireFiles = true)
	{
		if (!Raw.IsValid() || Raw->Type != EJson::Object)
		{
			Error = TEXT("material must be an object");
			return false;
		}
		const TSharedPtr<FJsonObject> O = Raw->AsObject();
		const TSharedPtr<FJsonValue> Version = Field(O, TEXT("version"));
		// Python checks type(version) is int: 1 is, 1.0 is not (the sidecar is read keeping each number's text).
		const bool bInt = JsonInt(Version, true) && Version->AsNumber() == FMath::RoundToDouble(Version->AsNumber());

		if (bInt && Version->AsNumber() > 1)
		{
			Error = FString::Printf(TEXT("material version %s is newer than this tir_import.py; update the bridge scripts"),
				*PyReprJson(Version, true));
			return false;
		}
		if (!bInt || Version->AsNumber() != 1)
		{
			Error = FString::Printf(TEXT("material version must be the integer 1, got %s"), *PyReprJson(Version, true));
			return false;
		}
		if (const TSharedPtr<FJsonValue> ConvField = O->TryGetField(TEXT("normal_convention")))
		{
			// Present (even as null): it must be one of the two names.
			FString Conv;
			if (ConvField->Type != EJson::String || ((Conv = ConvField->AsString()) != TEXT("directx") && Conv != TEXT("opengl")))
			{
				Error = FString::Printf(TEXT("normal_convention must be directx or opengl, got %s"), *PyReprJson(ConvField));
				return false;
			}
			Spec.NormalConvention = Conv;
		}
		const TSharedPtr<FJsonValue> RawLayers = Field(O, TEXT("layers"));
		if (!RawLayers.IsValid() || RawLayers->Type != EJson::Array || RawLayers->AsArray().Num() < 1
			|| RawLayers->AsArray().Num() > MaxMaterialLayers)
		{
			Error = FString::Printf(TEXT("a material needs 1 to %d layers"), MaxMaterialLayers);
			return false;
		}
		TSet<FString> Seen;
		for (const TSharedPtr<FJsonValue>& LV : RawLayers->AsArray())
		{
			const bool bObject = LV.IsValid() && LV->Type == EJson::Object;
			const TSharedPtr<FJsonObject> L = bObject ? LV->AsObject() : nullptr;
			const TSharedPtr<FJsonValue> NameV = bObject ? Field(L, TEXT("name")) : nullptr;
			if (!bObject || !NameV.IsValid() || NameV->Type != EJson::String || !LayerNameOk(NameV->AsString()))
			{
				Error = FString::Printf(TEXT("refusing a material layer name that is not a plain name: %s"),
					*PyReprJson(bObject ? NameV : LV));
				return false;
			}
			FMatLayer Out;
			Out.Name = NameV->AsString();
			const FString& N = Out.Name;
			if (Seen.Contains(N))
			{
				Error = FString::Printf(TEXT("material layer %s appears twice"), *N);
				return false;
			}
			Seen.Add(N);
			for (int32 R = 0; R < NumRoles; ++R)
			{
				const TSharedPtr<FJsonValue> FV = Field(L, RoleNames[R]);
				if (!FV.IsValid())
				{
					continue;
				}
				if (FV->Type != EJson::String || !PlainFileName(FV->AsString()))
				{
					Error = FString::Printf(TEXT("%s %s must be a plain file name in the push folder, got %s"), *N, RoleNames[R],
						*PyReprJson(FV));
					return false;
				}
				const FString F = FV->AsString();
				FString Stem, Ext;
				SplitExt(F, Stem, Ext);
				const FString Lower = Ext.ToLower();
				const bool bExtOk = Lower == TEXT(".png") || Lower == TEXT(".jpg") || Lower == TEXT(".jpeg") || Lower == TEXT(".tga");
				const FString CleanStem = Stem.Replace(TEXT("-"), TEXT("_"));
				if (!bExtOk || !LayerNameOk(CleanStem))
				{
					Error = FString::Printf(TEXT("%s %s: unsupported texture file %s"), *N, RoleNames[R], *PyReprText(F));
					return false;
				}
				FString Path;
				if (!ResolveInside(Folder, F, Path, Error))
				{
					return false;
				}
				if (bRequireFiles && !IFileManager::Get().FileExists(*Path))
				{
					Error = FString::Printf(TEXT("%s %s: %s is missing from the push"), *N, RoleNames[R], *F);
					return false;
				}
				Out.bHas[R] = true;
				Out.File[R] = Path;
				Out.Asset[R] = FString::Printf(TEXT("T_%s_%s"), *CleanStem, RoleSuffix[R]);
			}
			const TSharedPtr<FJsonValue> Tiling = L->TryGetField(TEXT("tiling_m"));
			if (Tiling.IsValid() && !PyNumber(Tiling, N + TEXT(" tiling_m"), MinTilingM, 100000.0, Out.TilingM, Error))
			{
				return false;
			}
			const TSharedPtr<FJsonValue> Tint = L->TryGetField(TEXT("tint"));
			if (Tint.IsValid() && !PyRgb(Tint, N + TEXT(" tint"), Out.Tint, Error))
			{
				return false;
			}
			const TSharedPtr<FJsonValue> Rough = L->TryGetField(TEXT("roughness_scale"));
			if (Rough.IsValid() && !PyNumber(Rough, N + TEXT(" roughness_scale"), 0.0, 4.0, Out.RoughnessScale, Error))
			{
				return false;
			}
			if (const TSharedPtr<FJsonValue> BlendV = L->TryGetField(TEXT("blend")))
			{
				if (BlendV->Type != EJson::String || (BlendV->AsString() != TEXT("weight") && BlendV->AsString() != TEXT("height")))
				{
					Error = FString::Printf(TEXT("%s blend must be weight or height, got %s"), *N, *PyReprJson(BlendV));
					return false;
				}
				Out.Blend = BlendV->AsString();
			}
			const TSharedPtr<FJsonValue> Sharp = L->TryGetField(TEXT("sharpness"));
			if (Sharp.IsValid() && !PyNumber(Sharp, N + TEXT(" sharpness"), 0.0, 1.0, Out.Sharpness, Error))
			{
				return false;
			}
			const TSharedPtr<FJsonValue> Fallback = L->TryGetField(TEXT("fallback"));
			if (Fallback.IsValid() && !PyRgb(Fallback, N + TEXT(" fallback"), Out.Fallback, Error))
			{
				return false;
			}
			if (const TSharedPtr<FJsonValue> Tri = L->TryGetField(TEXT("triplanar")))
			{
				if (Tri->Type != EJson::Boolean)
				{
					Error = FString::Printf(TEXT("%s triplanar must be true or false, got %s"), *N, *PyReprJson(Tri));
					return false;
				}
				Out.bTriplanar = Tri->AsBool();
			}
			if (const TSharedPtr<FJsonValue> ChannelV = L->TryGetField(TEXT("roughness_channel")))
			{
				if (ChannelV->Type != EJson::String || (ChannelV->AsString() != TEXT("r") && ChannelV->AsString() != TEXT("g")))
				{
					Error = FString::Printf(TEXT("%s roughness_channel must be r or g, got %s"), *N, *PyReprJson(ChannelV));
					return false;
				}
				Out.RoughChannel = ChannelV->AsString();
			}
			Spec.Layers.Add(MoveTemp(Out));
		}
		return true;
	}

	/**
	 * Short hash of the base material's structure (tir_import.material_sig): sha1 of json.dumps, 10 hex digits. A
	 * slot's texture that needs another sampler type than Tír's own (a virtual texture, a greyscale map) adds the
	 * layer's sampler types, which the Python bridge (no slots) never has.
	 */
	static FString MaterialSig(const FMatSpec& Spec)
	{
		auto B = [](bool V) { return V ? TEXT("true") : TEXT("false"); };
		FString Shape = FString::Printf(TEXT("[%d"), GraphVersion);
		for (const FMatLayer& L : Spec.Layers)
		{
			// Names pass LayerNameOk (ASCII letters, digits, _), blend is weight/height and the channel r/g: nothing
			// to escape.
			Shape += FString::Printf(TEXT(", [\"%s\", %s, %s, %s, \"%s\", %s, %s, \"%s\""), *L.Name, B(L.bHas[0]), B(L.bHas[1]),
				B(L.bHas[2]), *L.Blend, B(L.bTriplanar), B(L.bHas[HeightRole]), *L.RoughChannel);
			bool bOwnSamplers = false;
			for (int32 R = 0; R < NumRoles; ++R)
			{
				bOwnSamplers |= L.bHas[R] && L.Sampler[R] != RoleSampler[R];
			}
			if (bOwnSamplers)
			{
				TArray<FString> Types;
				for (int32 R = 0; R < NumRoles; ++R)
				{
					Types.Add(FString::FromInt(L.bHas[R] ? static_cast<int32>(L.Sampler[R]) : -1));
				}
				Shape += TEXT(", [") + FString::Join(Types, TEXT(", ")) + TEXT("]");
			}
			Shape += TEXT("]");
		}
		Shape += TEXT("]");
		return Sha1Hex(Shape, 10);
	}

	// ----------------------------------------------------------------------------------------------- textures

	/**
	 * /Game/Tir/Materials/Textures/<Name>, imported once and reused after that (tir_import.import_material_texture).
	 * Albedo is sRGB; normal maps get normal-map compression (green flipped for OpenGL-convention files); roughness
	 * is linear.
	 */
	static UTexture2D* ImportMaterialTexture(const FString& Path, const FString& Name, int32 Role, const FString& Convention,
		bool bSave, FRunLog& Log, FString& Error)
	{
		const FString Asset = FString::Printf(TEXT("%s/%s"), TexDir, *Name);
		bool bFresh = false;
		UObject* Obj = nullptr;
		if (UEditorAssetLibrary::DoesAssetExist(Asset))
		{
			Obj = UEditorAssetLibrary::LoadAsset(Asset);
		}
		else
		{
			FString ImportError;
			Obj = ImportTexture(Path, TexDir, Name, false, ImportError);
			bFresh = true;
			Log.Add(FString::Printf(TEXT("imported texture %s (%s)"), *Asset, RoleNames[Role]));
		}
		UTexture2D* Tex = Cast<UTexture2D>(Obj);
		if (!Tex)
		{
			Error = FString::Printf(TEXT("importing %s gave %s"), *FPaths::GetCleanFilename(Path), Obj ? *Obj->GetPathName() : TEXT("None"));
			return nullptr;
		}
		const bool bWantSrgb = Role == 0;
		const TextureCompressionSettings WantCompression = Role == 0 ? TC_Default : (Role == 1 ? TC_Normalmap : TC_Masks);
		const bool bWantFlip = Convention == TEXT("opengl");
		const bool bChanged = static_cast<bool>(Tex->SRGB) != bWantSrgb || Tex->CompressionSettings != WantCompression
			|| (Role == 1 && static_cast<bool>(Tex->bFlipGreenChannel) != bWantFlip);
		if (bChanged)
		{
			Tex->Modify();
			Tex->SRGB = bWantSrgb;
			Tex->CompressionSettings = WantCompression;
			if (Role == 1)
			{
				Tex->bFlipGreenChannel = bWantFlip;
			}
			Tex->PostEditChange();
		}
		if (bFresh || bChanged)
		{
			SaveTirAsset(Tex, bSave, Log);
		}
		return Tex;
	}

	// ----------------------------------------------------------------------------------------- the graph builder

	/**
	 * build_base_material's node/link/op helpers. The first failure is kept in Error and every later call does
	 * nothing (Python raised at that point), so the caller deletes the half-built material.
	 */
	struct FGraph
	{
		UMaterial* Mat = nullptr;
		FString Error;

		UMaterialExpression* NodeOf(UClass* Class, int32 X, int32 Y)
		{
			if (!Error.IsEmpty())
			{
				return nullptr;
			}
			UMaterialExpression* E = UMaterialEditingLibrary::CreateMaterialExpression(Mat, Class, X, Y);
			if (!E)
			{
				Error = FString::Printf(TEXT("could not create a %s"), *Class->GetName());
			}
			return E;
		}

		template <class T>
		T* Node(int32 X, int32 Y, TFunctionRef<void(T&)> Init)
		{
			T* E = Cast<T>(NodeOf(T::StaticClass(), X, Y));
			if (E)
			{
				Init(*E);
			}
			return E;
		}

		template <class T>
		T* Node(int32 X, int32 Y)
		{
			return Cast<T>(NodeOf(T::StaticClass(), X, Y));
		}

		void Link(UMaterialExpression* A, UMaterialExpression* B, const FString& Pin, const FString& Out = FString())
		{
			if (!Error.IsEmpty())
			{
				return;
			}
			if (!A || !B || !UMaterialEditingLibrary::ConnectMaterialExpressions(A, Out, B, Pin))
			{
				Error = FString::Printf(TEXT("could not connect %s.%s -> %s.%s"), A ? *A->GetName() : TEXT("None"), *Out,
					B ? *B->GetName() : TEXT("None"), *Pin);
			}
		}

		template <class T>
		UMaterialExpression* Op(UMaterialExpression* A, UMaterialExpression* B, int32 X, int32 Y, const FString& OutA = FString(),
			const FString& OutB = FString())
		{
			UMaterialExpression* M = Node<T>(X, Y);
			Link(A, M, TEXT("A"), OutA);
			Link(B, M, TEXT("B"), OutB);
			return M;
		}

		UMaterialExpression* Mul(UMaterialExpression* A, UMaterialExpression* B, int32 X, int32 Y, const FString& OutA = FString(),
			const FString& OutB = FString())
		{
			return Op<UMaterialExpressionMultiply>(A, B, X, Y, OutA, OutB);
		}

		UMaterialExpression* Add(UMaterialExpression* A, UMaterialExpression* B, int32 X, int32 Y, const FString& OutA = FString(),
			const FString& OutB = FString())
		{
			return Op<UMaterialExpressionAdd>(A, B, X, Y, OutA, OutB);
		}

		/** A component mask of `Src` (every channel set explicitly: CreateMaterialExpression defaults R and G on). */
		UMaterialExpression* Mask(UMaterialExpression* Src, int32 X, int32 Y, const FString& Out, bool R, bool G, bool B)
		{
			UMaterialExpression* M = Node<UMaterialExpressionComponentMask>(X, Y, [R, G, B](UMaterialExpressionComponentMask& E)
			{
				E.R = R;
				E.G = G;
				E.B = B;
				E.A = false;
			});
			Link(Src, M, FString(), Out);
			return M;
		}

		UMaterialExpression* Scalar(const FString& Name, double Default, int32 X, int32 Y, const FString& Group)
		{
			return Node<UMaterialExpressionScalarParameter>(X, Y, [&](UMaterialExpressionScalarParameter& E)
			{
				E.ParameterName = FName(*Name);
				E.DefaultValue = static_cast<float>(Default);
				E.Group = FName(*Group);
			});
		}
	};

	/** Output pin name: the first of `Wanted` the expression has, else its default output (tir_import._out). */
	static FString OutPin(UMaterialExpression* Expr, const TCHAR* Wanted)
	{
		if (!Expr)
		{
			return FString();
		}
		const TArray<FString> Names = UMaterialEditingLibrary::GetMaterialExpressionOutputNames(Expr);
		return Names.Contains(Wanted) ? FString(Wanted) : FString();
	}

	static TArray<FLayerBlendInput> BlendInputs(const FMatSpec& Spec)
	{
		TArray<FLayerBlendInput> Out;
		for (const FMatLayer& L : Spec.Layers)
		{
			FLayerBlendInput In;
			In.LayerName = FName(*L.Name);
			In.BlendType = L.IsHeight() ? LB_HeightBlend : LB_WeightBlend;
			In.ConstHeightInput = 0.5f;
			Out.Add(In);
		}
		return Out;
	}

	struct FPin
	{
		UMaterialExpression* E = nullptr;
		FString Out;
	};

	static FLinearColor Linear(const double Rgb[3], double Alpha)
	{
		return FLinearColor(static_cast<float>(FMath::Pow(Rgb[0], 2.2)), static_cast<float>(FMath::Pow(Rgb[1], 2.2)),
			static_cast<float>(FMath::Pow(Rgb[2], 2.2)), static_cast<float>(Alpha));
	}

	/**
	 * M_TirLandscape_<sig> (tir_import.build_base_material). Per layer: its textures (texture object parameters
	 * "<L> Albedo", "<L> Normal", "<L> Roughness Map") sampled at "<L> Tiling (m)" up close and at "<L> Far Tiling (m)"
	 * far away, faded between by camera distance; a triplanar layer is projected from the sides as well as from above.
	 * Three Landscape Layer Blends (base colour, normal, roughness); roughness is the channel of "<L> Roughness Map"
	 * that "<L> Roughness Channel" picks; height blend uses "<L> Height Map", else the colour's luminance, centred on
	 * "<L> Height Centre" and sharpened by "<L> Sharpness". Missing maps fall back to the layer's colour, a flat normal
	 * and a constant roughness; the blended colour gets large lighter and darker patches; the first layer fills weight
	 * gaps.
	 */
	static UMaterial* BuildBaseMaterial(const FString& Path, const FMatSpec& Spec, bool bSave, FRunLog& Log, FString& Error)
	{
		FString Folder, Name;
		Path.Split(TEXT("/"), &Folder, &Name, ESearchCase::CaseSensitive, ESearchDir::FromEnd);
		UMaterial* Mat = Cast<UMaterial>(FAssetToolsModule::GetModule().Get().CreateAsset(Name, Folder, UMaterial::StaticClass(),
			NewObject<UMaterialFactoryNew>()));
		if (!Mat)
		{
			Error = FString::Printf(TEXT("could not create %s"), *Path);
			return nullptr;
		}
		FGraph G;
		G.Mat = Mat;
		const FString NoOut;

		const int32 X = -4200; // left edge of the shared inputs
		// Landscape-plane metres: landscape coordinates (quads) times one quad in metres, set by Tír per landscape.
		UMaterialExpression* Coords = G.Node<UMaterialExpressionLandscapeLayerCoords>(X, -900,
			[](UMaterialExpressionLandscapeLayerCoords& E) { E.MappingScale = 1.0f; });
		UMaterialExpression* Quad = G.Node<UMaterialExpressionVectorParameter>(X, -750, [](UMaterialExpressionVectorParameter& E)
		{
			E.ParameterName = FName(QuadParam);
			E.DefaultValue = FLinearColor(1.0f, 1.0f, 0.0f, 0.0f);
			E.Group = FName(TEXT("Tir"));
		});
		UMaterialExpression* QuadXY = G.Mask(Quad, X + 200, -750, OutPin(Quad, TEXT("RGB")), true, true, false);
		UMaterialExpression* Metres = G.Mul(Coords, QuadXY, X + 400, -850);

		// World position in metres, for the side projections; world normal weights for the triplanar blend.
		bool bAnyTri = false;
		for (const FMatLayer& L : Spec.Layers)
		{
			bAnyTri |= L.bTriplanar;
		}
		UMaterialExpression* SideX = nullptr;
		UMaterialExpression* SideY = nullptr;
		UMaterialExpression* TriW[3] = {nullptr, nullptr, nullptr};
		if (bAnyTri)
		{
			UMaterialExpression* Wp = G.Node<UMaterialExpressionWorldPosition>(X, -600);
			UMaterialExpression* Wpm = G.Node<UMaterialExpressionDivide>(X + 200, -600, [](UMaterialExpressionDivide& E) { E.ConstB = 100.0f; });
			G.Link(Wp, Wpm, TEXT("A"));
			SideX = G.Mask(Wpm, X + 400, -650, NoOut, false, true, true); // seen along X: Y, Z
			SideY = G.Mask(Wpm, X + 400, -550, NoOut, true, false, true); // seen along Y: X, Z
			UMaterialExpression* Vn = G.Node<UMaterialExpressionVertexNormalWS>(X, -450);
			UMaterialExpression* An = G.Node<UMaterialExpressionAbs>(X + 200, -450);
			G.Link(Vn, An, NoOut);
			UMaterialExpression* Pw = G.Node<UMaterialExpressionPower>(X + 350, -450,
				[](UMaterialExpressionPower& E) { E.ConstExponent = static_cast<float>(TriplanarPower); });
			G.Link(An, Pw, TEXT("Base"));
			UMaterialExpression* Ones = G.Node<UMaterialExpressionConstant3Vector>(X + 350, -350,
				[](UMaterialExpressionConstant3Vector& E) { E.Constant = FLinearColor(1.0f, 1.0f, 1.0f, 1.0f); });
			UMaterialExpression* TotalW = G.Op<UMaterialExpressionDotProduct>(Pw, Ones, X + 500, -400);
			UMaterialExpression* Wn = G.Op<UMaterialExpressionDivide>(Pw, TotalW, X + 650, -450);
			for (int32 K = 0; K < 3; ++K)
			{
				TriW[K] = G.Mask(Wn, X + 800, -500 + 60 * K, NoOut, K == 0, K == 1, K == 2);
			}
		}

		// Camera distance in metres -> far fade 0..1.
		const FString GroupD = TEXT("Tir Distance");
		UMaterialExpression* Params[UE_ARRAY_COUNT(DistanceParams)] = {};
		for (int32 K = 0; K < static_cast<int32>(UE_ARRAY_COUNT(DistanceParams)); ++K)
		{
			Params[K] = G.Scalar(DistanceParams[K].Name, DistanceParams[K].Value, X, -1500 + 100 * K, GroupD);
		}
		UMaterialExpression* FarStart = Params[0];
		UMaterialExpression* FarEnd = Params[1];
		UMaterialExpression* MacroSize = Params[2];
		UMaterialExpression* MacroStrength = Params[3];
		UMaterialExpression* Cam = G.Node<UMaterialExpressionCameraPositionWS>(X + 200, -1300);
		UMaterialExpression* Wpos = G.Node<UMaterialExpressionWorldPosition>(X + 200, -1200);
		UMaterialExpression* Dist = G.Op<UMaterialExpressionDistance>(Wpos, Cam, X + 400, -1250);
		UMaterialExpression* DistM = G.Node<UMaterialExpressionDivide>(X + 550, -1250, [](UMaterialExpressionDivide& E) { E.ConstB = 100.0f; });
		G.Link(Dist, DistM, TEXT("A"));
		UMaterialExpression* Past = G.Op<UMaterialExpressionSubtract>(DistM, FarStart, X + 700, -1250);
		UMaterialExpression* Span = G.Op<UMaterialExpressionSubtract>(FarEnd, FarStart, X + 700, -1150);
		UMaterialExpression* Span1 = G.Node<UMaterialExpressionMax>(X + 850, -1150, [](UMaterialExpressionMax& E) { E.ConstB = 1.0f; });
		G.Link(Span, Span1, TEXT("A"));
		UMaterialExpression* Fade = G.Node<UMaterialExpressionSaturate>(X + 1150, -1250);
		G.Link(G.Op<UMaterialExpressionDivide>(Past, Span1, X + 1000, -1250), Fade, NoOut);

		// Macro variation: value noise over the landscape plane, 0..1 -> 1 -+ strength.
		UMaterialExpression* MacroUv = G.Op<UMaterialExpressionDivide>(Metres, MacroSize, X + 700, -1000);
		UMaterialExpression* MacroPos = G.Node<UMaterialExpressionAppendVector>(X + 850, -1000);
		G.Link(MacroUv, MacroPos, TEXT("A"));
		G.Link(G.Node<UMaterialExpressionConstant>(X + 700, -900, [](UMaterialExpressionConstant& E) { E.R = 0.0f; }), MacroPos, TEXT("B"));
		UMaterialExpression* Noise = G.Node<UMaterialExpressionNoise>(X + 1000, -1000, [](UMaterialExpressionNoise& E)
		{
			E.Scale = 1.0f;
			E.Levels = 4;
			E.OutputMin = -1.0f;
			E.OutputMax = 1.0f;
			E.bTurbulence = false;
			E.NoiseFunction = NOISEFUNCTION_ValueALU;
		});
		G.Link(MacroPos, Noise, TEXT("World Position"));
		UMaterialExpression* Swing = G.Mul(Noise, MacroStrength, X + 1200, -1000);
		UMaterialExpression* Macro = G.Node<UMaterialExpressionAdd>(X + 1350, -1000, [](UMaterialExpressionAdd& E) { E.ConstB = 1.0f; });
		G.Link(Swing, Macro, TEXT("A"));

		// Three layer blends: base colour, normal, roughness. Setting Layers changes the pins, so post-edit-change.
		UMaterialExpression* Blends[3] = {nullptr, nullptr, nullptr};
		for (int32 K = 0; K < 3; ++K)
		{
			Blends[K] = G.Node<UMaterialExpressionLandscapeLayerBlend>(0, K * 400, [&Spec](UMaterialExpressionLandscapeLayerBlend& E)
			{
				E.Layers = BlendInputs(Spec);
				E.PostEditChange();
			});
		}
		UMaterialExpression* LumW = G.Node<UMaterialExpressionConstant3Vector>(-2000, -300,
			[](UMaterialExpressionConstant3Vector& E) { E.Constant = FLinearColor(0.2126f, 0.7152f, 0.0722f, 1.0f); });

		FPin First[3]; // the first layer's (expression, output) per blend: it fills weight gaps
		for (int32 I = 0; I < Spec.Layers.Num(); ++I)
		{
			const FMatLayer& L = Spec.Layers[I];
			const FString& N = L.Name;
			const int32 Y = I * 1200;
			const FString Group = N;
			UMaterialExpression* Tiling = G.Scalar(N + TEXT(" Tiling (m)"), L.TilingM, -3400, Y, Group);
			UMaterialExpression* FarTiling = G.Scalar(N + TEXT(" Far Tiling (m)"), L.TilingM * FarTilingFactor, -3400, Y + 100, Group);
			UMaterialExpression* Objs[NumRoles] = {nullptr, nullptr, nullptr, nullptr};
			for (int32 K = 0; K < NumRoles; ++K)
			{
				if (L.Uses(K))
				{
					Objs[K] = G.Node<UMaterialExpressionTextureObjectParameter>(-3400, Y + 250 + K * 120,
						[&](UMaterialExpressionTextureObjectParameter& E)
						{
							E.ParameterName = FName(*FString::Printf(TEXT("%s %s"), *N, RoleParam[K]));
							E.Texture = L.Texture[K];
							E.Group = FName(*Group);
							E.SamplerType = L.Sampler[K];
						});
				}
			}
			TMap<FString, TArray<UMaterialExpression*>> Uvs;

			// UVs per projection at this tiling: (top,) or (top, side X, side Y) for a triplanar layer.
			auto PlaneUvs = [&](UMaterialExpression* Tile, const FString& Key, int32 PX, int32 PY) -> TArray<UMaterialExpression*>
			{
				if (!Uvs.Contains(Key))
				{
					TArray<UMaterialExpression*> Planes = {Metres};
					if (L.bTriplanar)
					{
						Planes.Add(SideX);
						Planes.Add(SideY);
					}
					TArray<UMaterialExpression*> Got;
					for (int32 J = 0; J < Planes.Num(); ++J)
					{
						Got.Add(G.Op<UMaterialExpressionDivide>(Planes[J], Tile, PX, PY + 60 * J));
					}
					Uvs.Add(Key, Got);
				}
				return Uvs[Key];
			};

			// (expression, output) of this layer's role at one tiling, triplanar-blended when the layer is.
			auto Sample = [&](int32 Role, UMaterialExpression* Tile, const FString& Key, const FString& Out, int32 SX, int32 SY) -> FPin
			{
				TArray<UMaterialExpression*> Got;
				const TArray<UMaterialExpression*> Planes = PlaneUvs(Tile, Key, SX - 300, SY);
				for (int32 J = 0; J < Planes.Num(); ++J)
				{
					const EMaterialSamplerType Type = L.Sampler[Role];
					UMaterialExpression* T = G.Node<UMaterialExpressionTextureSample>(SX, SY + 160 * J,
						[Type](UMaterialExpressionTextureSample& E)
						{
							E.SamplerSource = SSM_Wrap_WorldGroupSettings;
							E.SamplerType = Type;
						});
					G.Link(Objs[Role], T, TEXT("Tex"));
					G.Link(Planes[J], T, TEXT("UVs"));
					Got.Add(T);
				}
				if (Got.Num() == 1)
				{
					return {Got[0], Out};
				}
				// top weight is the normal's Z; side X its X; side Y its Y.
				UMaterialExpression* Acc = G.Mul(Got[0], TriW[2], SX + 200, SY, Out);
				UMaterialExpression* const SideSamples[2] = {Got[1], Got[2]};
				UMaterialExpression* const SideWeights[2] = {TriW[0], TriW[1]};
				for (int32 J = 0; J < 2; ++J)
				{
					UMaterialExpression* Term = G.Mul(SideSamples[J], SideWeights[J], SX + 200, SY + 80, Out);
					Acc = G.Add(Acc, Term, SX + 350, SY);
				}
				return {Acc, FString()};
			};

			auto NearFar = [&](int32 Role, const FString& Out, int32 NX, int32 NY) -> FPin
			{
				const FPin A = Sample(Role, Tiling, TEXT("near"), Out, NX, NY);
				const FPin B = Sample(Role, FarTiling, TEXT("far"), Out, NX, NY + 500);
				UMaterialExpression* Lp = G.Node<UMaterialExpressionLinearInterpolate>(NX + 550, NY);
				G.Link(A.E, Lp, TEXT("A"), A.Out);
				G.Link(B.E, Lp, TEXT("B"), B.Out);
				G.Link(Fade, Lp, TEXT("Alpha"));
				return {Lp, FString()};
			};

			UMaterialExpression* Tint = G.Node<UMaterialExpressionVectorParameter>(-1200, Y, [&](UMaterialExpressionVectorParameter& E)
			{
				E.ParameterName = FName(*(N + TEXT(" Tint")));
				E.DefaultValue = FLinearColor(static_cast<float>(L.Tint[0]), static_cast<float>(L.Tint[1]), static_cast<float>(L.Tint[2]), 1.0f);
				E.Group = FName(*Group);
			});
			FPin Colour;
			if (L.bHas[0])
			{
				Colour = NearFar(0, TEXT("RGB"), -2800, Y);
			}
			else
			{
				// The sidecar's fallback is the mean albedo in sRGB, as in Tír's colour model.
				Colour.E = G.Node<UMaterialExpressionVectorParameter>(-1500, Y, [&](UMaterialExpressionVectorParameter& E)
				{
					E.ParameterName = FName(*(N + TEXT(" Colour")));
					E.DefaultValue = Linear(L.Fallback, 1.0);
					E.Group = FName(*Group);
				});
				Colour.Out = OutPin(Colour.E, TEXT("RGB"));
			}
			UMaterialExpression* Base = G.Mul(Colour.E, Tint, -1000, Y, Colour.Out, OutPin(Tint, TEXT("RGB")));
			G.Link(Base, Blends[0], TEXT("Layer ") + N);
			FPin Normal;
			if (L.bHas[1])
			{
				Normal = NearFar(1, TEXT("RGB"), -2800, Y + 300);
			}
			else
			{
				Normal.E = G.Node<UMaterialExpressionConstant3Vector>(-1000, Y + 200,
					[](UMaterialExpressionConstant3Vector& E) { E.Constant = FLinearColor(0.0f, 0.0f, 1.0f, 1.0f); });
			}
			G.Link(Normal.E, Blends[1], TEXT("Layer ") + N, Normal.Out);
			UMaterialExpression* RScale = G.Scalar(N + TEXT(" Roughness"), L.RoughnessScale, -1200, Y + 400, Group);
			UMaterialExpression* Rough = nullptr;
			if (L.bHas[2])
			{
				// roughness = the map's channel "<L> Roughness Channel" picks (R, or G of an ORM map) * "<L> Roughness"
				const FPin RMap = Sample(2, Tiling, TEXT("near"), TEXT("RGB"), -2800, Y + 900);
				UMaterialExpression* Channel = G.Node<UMaterialExpressionVectorParameter>(-1500, Y + 450, [&](UMaterialExpressionVectorParameter& E)
				{
					E.ParameterName = FName(*(N + TEXT(" Roughness Channel")));
					E.DefaultValue = L.RoughChannel == TEXT("g") ? FLinearColor(0.0f, 1.0f, 0.0f, 0.0f) : FLinearColor(1.0f, 0.0f, 0.0f, 0.0f);
					E.Group = FName(*Group);
				});
				UMaterialExpression* RValue = G.Op<UMaterialExpressionDotProduct>(RMap.E, Channel, -1200, Y + 450, RMap.Out, OutPin(Channel, TEXT("RGB")));
				Rough = G.Mul(RValue, RScale, -1000, Y + 400);
			}
			else
			{
				Rough = G.Node<UMaterialExpressionMultiply>(-1000, Y + 400, [](UMaterialExpressionMultiply& E) { E.ConstA = 0.85f; });
				G.Link(RScale, Rough, TEXT("B"));
			}
			G.Link(Rough, Blends[2], TEXT("Layer ") + N);
			if (I == 0)
			{
				First[0] = {Base, FString()};
				First[1] = Normal;
				First[2] = {Rough, FString()};
			}
			if (L.IsHeight())
			{
				// height = saturate((h - "<L> Height Centre") * (1 + 15 * sharpness) + 0.5), h the height map or the
				// colour's luminance, the centre that texture's mean (set by Tír): a dark or a light texture still
				// averages 0.5, so a 50/50 edge between two height layers stays theirs.
				UMaterialExpression* Sharp = G.Scalar(N + TEXT(" Sharpness"), L.Sharpness, -1200, Y + 550, Group);
				FPin H0;
				if (L.Uses(HeightRole))
				{
					H0 = Sample(HeightRole, Tiling, TEXT("near"), TEXT("R"), -2400, Y + 900);
				}
				else if (L.bHas[0])
				{
					H0.E = G.Node<UMaterialExpressionDotProduct>(-1000, Y + 550);
					G.Link(Colour.E, H0.E, TEXT("A"), Colour.Out);
					G.Link(LumW, H0.E, TEXT("B"));
				}
				else
				{
					H0.E = G.Node<UMaterialExpressionConstant>(-1000, Y + 550, [](UMaterialExpressionConstant& E) { E.R = 0.5f; });
				}
				UMaterialExpression* CentreP = G.Scalar(N + TEXT(" Height Centre"), L.HeightCentre, -1200, Y + 700, Group);
				UMaterialExpression* Centred = G.Op<UMaterialExpressionSubtract>(H0.E, CentreP, -850, Y + 550, H0.Out);
				UMaterialExpression* Gain = G.Node<UMaterialExpressionMultiply>(-850, Y + 650, [](UMaterialExpressionMultiply& E) { E.ConstA = 15.0f; });
				G.Link(Sharp, Gain, TEXT("B"));
				UMaterialExpression* Gain1 = G.Node<UMaterialExpressionAdd>(-700, Y + 650, [](UMaterialExpressionAdd& E) { E.ConstB = 1.0f; });
				G.Link(Gain, Gain1, TEXT("A"));
				UMaterialExpression* H = G.Mul(Centred, Gain1, -600, Y + 550);
				UMaterialExpression* H5 = G.Node<UMaterialExpressionAdd>(-450, Y + 550, [](UMaterialExpressionAdd& E) { E.ConstB = 0.5f; });
				G.Link(H, H5, TEXT("A"));
				UMaterialExpression* Hs = G.Node<UMaterialExpressionSaturate>(-300, Y + 550);
				G.Link(H5, Hs, NoOut);
				for (UMaterialExpression* B : Blends)
				{
					G.Link(Hs, B, TEXT("Height ") + N);
				}
			}
		}

		// gap = saturate(1 - the layers' weights summed); each output = blend + gap * the first layer's value.
		UMaterialExpression* Total = nullptr;
		for (int32 I = 0; I < Spec.Layers.Num(); ++I)
		{
			const FString& LayerName = Spec.Layers[I].Name;
			UMaterialExpression* W = G.Node<UMaterialExpressionLandscapeLayerSample>(0, -800 - I * 100,
				[&LayerName](UMaterialExpressionLandscapeLayerSample& E)
				{
					E.ParameterName = FName(*LayerName);
					E.PreviewWeight = 0.0f;
				});
			if (Total)
			{
				UMaterialExpression* S = G.Node<UMaterialExpressionAdd>(200, -800 - I * 100);
				G.Link(Total, S, TEXT("A"));
				G.Link(W, S, TEXT("B"));
				W = S;
			}
			Total = W;
		}
		UMaterialExpression* OneMinus = G.Node<UMaterialExpressionOneMinus>(400, -800);
		G.Link(Total, OneMinus, NoOut);
		UMaterialExpression* Gap = G.Node<UMaterialExpressionSaturate>(550, -800);
		G.Link(OneMinus, Gap, NoOut);
		const EMaterialProperty Pins[3] = {MP_BaseColor, MP_Normal, MP_Roughness};
		for (int32 K = 0; K < 3; ++K)
		{
			UMaterialExpression* Fill = G.Mul(First[K].E, Gap, 400, K * 400 + 200, First[K].Out);
			UMaterialExpression* Filled = G.Add(Blends[K], Fill, 600, K * 400);
			if (K == 0)
			{
				Filled = G.Mul(Filled, Macro, 800, 0);
			}
			if (G.Error.IsEmpty() && Filled)
			{
				UMaterialEditingLibrary::ConnectMaterialProperty(Filled, FString(), Pins[K]);
			}
		}
		if (!G.Error.IsEmpty())
		{
			Error = G.Error;
			return nullptr;
		}
		UMaterialEditingLibrary::RecompileMaterial(Mat);
		SaveTirAsset(Mat, bSave, Log);
		Log.Add(FString::Printf(TEXT("created base material %s"), *Path));
		return Mat;
	}

	// ------------------------------------------------------------------------------------ the student's values

	/** Python's float() of a json.loads value; false where float() raises. */
	static bool PyFloat(const TSharedPtr<FJsonValue>& V, double& Out)
	{
		if (!V.IsValid())
		{
			return false;
		}
		switch (V->Type)
		{
		case EJson::Number:
			Out = V->AsNumber();
			return true;
		case EJson::Boolean:
			Out = V->AsBool() ? 1.0 : 0.0;
			return true;
		case EJson::String:
		{
			const FString S = V->AsString().TrimStartAndEnd();
			if (S.IsEmpty() || !FCString::IsNumeric(*S))
			{
				return false;
			}
			Out = FCString::Atod(*S);
			return true;
		}
		default:
			return false;
		}
	}

	static bool SameScalar(double A, const TSharedPtr<FJsonValue>& B)
	{
		double Bv = 0;
		return PyFloat(B, Bv) && FMath::Abs(A - Bv) <= 1e-4 * FMath::Max(1.0, FMath::Abs(A));
	}

	/** tir_import._same(have, last) with `have` one number or three. */
	static bool Same(const TArray<double>& Have, bool bVector, const TSharedPtr<FJsonValue>& Last)
	{
		if (!bVector)
		{
			return SameScalar(Have[0], Last);
		}
		if (!Last.IsValid() || Last->Type != EJson::Array || Last->AsArray().Num() != Have.Num())
		{
			return false;
		}
		for (int32 I = 0; I < Have.Num(); ++I)
		{
			if (!SameScalar(Have[I], Last->AsArray()[I]))
			{
				return false;
			}
		}
		return true;
	}

	/** _same(have, value) where value is what Tír sends now. */
	static bool SameValues(const TArray<double>& A, const TArray<double>& B)
	{
		if (A.Num() != B.Num())
		{
			return false;
		}
		for (int32 I = 0; I < A.Num(); ++I)
		{
			if (FMath::Abs(A[I] - B[I]) > 1e-4 * FMath::Max(1.0, FMath::Abs(A[I])))
			{
				return false;
			}
		}
		return true;
	}

	/** tir_import._fmt. */
	static FString Fmt(const TArray<double>& V, bool bVector)
	{
		if (!bVector)
		{
			return PyG(V[0]);
		}
		TArray<FString> Parts;
		for (double C : V)
		{
			Parts.Add(PyG(C));
		}
		return TEXT("(") + FString::Join(Parts, TEXT(", ")) + TEXT(")");
	}

	/** json.loads(text) for a metadata tag; null for empty text, invalid JSON or JSON null (Python's None). */
	static TSharedPtr<FJsonValue> LoadTag(const FString& Text)
	{
		if (Text.IsEmpty())
		{
			return nullptr;
		}
		// Wrapped in an array so a bare number or string parses as well.
		TArray<TSharedPtr<FJsonValue>> Items;
		const TSharedRef<TJsonReader<>> Reader = TJsonReaderFactory<>::Create(TEXT("[") + Text + TEXT("]"));
		if (!FJsonSerializer::Deserialize(Reader, Items) || Items.Num() != 1 || !Items[0].IsValid() || Items[0]->Type == EJson::Null)
		{
			return nullptr;
		}
		return Items[0];
	}

	/**
	 * Tiling, far tiling, tint, roughness, sharpness and the distance and macro values: each set only when the
	 * instance still holds what Tír sent last time (TirSent.<param> metadata tags), or on the first send. A value
	 * the student changed is kept (tir_import.set_student_params). Returns warnings.
	 */
	static TArray<FString> SetStudentParams(UMaterialInstanceConstant* Mi, const FMatSpec& Spec)
	{
		TArray<FName> ScalarNames, VectorNames;
		UMaterialEditingLibrary::GetScalarParameterNames(Mi, ScalarNames);
		UMaterialEditingLibrary::GetVectorParameterNames(Mi, VectorNames);
		struct FWanted
		{
			FString Param;
			TArray<double> Value;
			bool bVector;
		};
		TArray<FWanted> Wanted;
		for (const FDistanceParam& P : DistanceParams)
		{
			Wanted.Add({P.Name, {P.Value}, false});
		}
		for (const FMatLayer& L : Spec.Layers)
		{
			const FString& N = L.Name;
			Wanted.Add({N + TEXT(" Tiling (m)"), {L.TilingM}, false});
			Wanted.Add({N + TEXT(" Far Tiling (m)"), {L.TilingM * FarTilingFactor}, false});
			Wanted.Add({N + TEXT(" Tint"), {L.Tint[0], L.Tint[1], L.Tint[2]}, true});
			Wanted.Add({N + TEXT(" Roughness"), {L.RoughnessScale}, false});
			if (L.IsHeight())
			{
				Wanted.Add({N + TEXT(" Sharpness"), {L.Sharpness}, false});
			}
		}
		TArray<FString> Warnings;
		for (const FWanted& W : Wanted)
		{
			const FName Param(*W.Param);
			if (!(W.bVector ? VectorNames : ScalarNames).Contains(Param))
			{
				continue;
			}
			TArray<double> Have;
			if (W.bVector)
			{
				const FLinearColor C = UMaterialEditingLibrary::GetMaterialInstanceVectorParameterValue(Mi, Param);
				Have = {C.R, C.G, C.B};
			}
			else
			{
				Have = {UMaterialEditingLibrary::GetMaterialInstanceScalarParameterValue(Mi, Param)};
			}
			const FName Tag(*FString::Printf(TEXT("%s.%s"), SentTag, *W.Param));
			const TSharedPtr<FJsonValue> Last = LoadTag(UEditorAssetLibrary::GetMetadataTag(Mi, Tag));
			if (!Last.IsValid() || Same(Have, W.bVector, Last))
			{
				if (W.bVector)
				{
					UMaterialEditingLibrary::SetMaterialInstanceVectorParameterValue(Mi, Param,
						FLinearColor(static_cast<float>(W.Value[0]), static_cast<float>(W.Value[1]), static_cast<float>(W.Value[2]), 1.0f));
				}
				else
				{
					UMaterialEditingLibrary::SetMaterialInstanceScalarParameterValue(Mi, Param, static_cast<float>(W.Value[0]));
				}
			}
			else if (!SameValues(Have, W.Value))
			{
				Warnings.Add(FString::Printf(TEXT("kept your %s = %s in %s (Tir sent %s)"), *W.Param, *Fmt(Have, W.bVector), *Mi->GetName(),
					*Fmt(W.Value, W.bVector)));
			}
			UEditorAssetLibrary::SetMetadataTag(Mi, Tag, W.bVector ? JsonNumbers(W.Value) : JsonNumber(W.Value[0]));
		}
		return Warnings;
	}

	// --------------------------------------------------------------------------------------- the instance

	/** The material's package path ("/Game/Tir/M_TirLayers" of "/Game/Tir/M_TirLayers.M_TirLayers"). */
	static FString PackagePathOf(const UObject* Obj)
	{
		FString Path = Obj->GetPathName();
		int32 Dot = INDEX_NONE;
		if (Path.FindChar(TEXT('.'), Dot))
		{
			Path.LeftInline(Dot);
		}
		return Path;
	}

	/** MI_Tir_<label>_<6 hex of the actor's path>: two landscapes with the same label get their own instance. */
	static FString InstanceName(const ALandscape* Land)
	{
		return TEXT("MI_Tir_") + LandscapeKey(Land);
	}

	/** The base material at BasePath, built when missing; a build that fails part-way is deleted. */
	static UMaterialInterface* EnsureBaseMaterial(const FString& BasePath, const FMatSpec& Spec, bool bSave, FRunLog& Log, FString& Error)
	{
		if (UEditorAssetLibrary::DoesAssetExist(BasePath))
		{
			UObject* Obj = UEditorAssetLibrary::LoadAsset(BasePath);
			UMaterialInterface* Base = Cast<UMaterialInterface>(Obj);
			if (!Base)
			{
				Error = FString::Printf(TEXT("%s is not a material"), *BasePath);
			}
			return Base;
		}
		UMaterial* Built = BuildBaseMaterial(BasePath, Spec, bSave, Log, Error);
		if (!Built && UEditorAssetLibrary::DoesAssetExist(BasePath))
		{
			UEditorAssetLibrary::DeleteAsset(BasePath);
		}
		return Built;
	}

	/**
	 * Instances made before the name carried the actor's path were MI_Tir_<label>. When this landscape still uses
	 * one, its copy becomes this landscape's instance, with the student's values and Tír's last-sent tags.
	 */
	static bool AdoptOldInstance(ALandscape* Land, const FString& MiPath, FRunLog& Log)
	{
		UMaterialInterface* Current = Land->LandscapeMaterial;
		const FString OldPath = FString::Printf(TEXT("%s/MI_Tir_%s"), MatDir, *LandscapeLabel(Land));
		if (!Current || PackagePathOf(Current) != OldPath)
		{
			return false;
		}
		UObject* Mi = UEditorAssetLibrary::DuplicateAsset(OldPath, MiPath);
		if (!Mi)
		{
			return false;
		}
		const FString Prefix = FString(SentTag) + TEXT(".");
		for (const TPair<FName, FString>& Pair : UEditorAssetLibrary::GetMetadataTagValues(Current))
		{
			if (Pair.Key.ToString().StartsWith(Prefix, ESearchCase::CaseSensitive))
			{
				UEditorAssetLibrary::SetMetadataTag(Mi, Pair.Key, Pair.Value);
			}
		}
		Log.Add(FString::Printf(TEXT("copied %s to %s"), *OldPath, *MiPath));
		return true;
	}

	// ------------------------------------------------------------------------------------- slot materials (D4)

	/** What a slot material's texture parameter holds. */
	enum class ESlotRole : uint8
	{
		None,
		Colour,
		Normal,
		Orm,
		Rough,
		Height
	};

	/** A parameter name lower-cased without spaces, "_" and "-": "Base_Color" and "base color" are "basecolor". */
	static FString Squash(const FString& Name)
	{
		FString Out = Name.ToLower();
		Out.ReplaceInline(TEXT(" "), TEXT(""));
		Out.ReplaceInline(TEXT("_"), TEXT(""));
		Out.ReplaceInline(TEXT("-"), TEXT(""));
		return Out;
	}

	static bool ContainsAny(const FString& S, std::initializer_list<const TCHAR*> Words)
	{
		for (const TCHAR* W : Words)
		{
			if (S.Contains(W, ESearchCase::CaseSensitive))
			{
				return true;
			}
		}
		return false;
	}

	/**
	 * A texture parameter's role from its name: Normal; then ORM, MetallicRoughness, ARM, Packed or Mask (roughness in
	 * green); then Rough (roughness in red); then Height, Displacement or Disp; then BaseColor, Albedo, Diffuse or
	 * Color. Normal comes first because "normal" contains "orm"; an opacity mask is none of these.
	 */
	static ESlotRole RoleByName(const FString& Param)
	{
		const FString N = Squash(Param);
		if (N.Contains(TEXT("opacity"), ESearchCase::CaseSensitive))
		{
			return ESlotRole::None;
		}
		if (N.Contains(TEXT("normal"), ESearchCase::CaseSensitive))
		{
			return ESlotRole::Normal;
		}
		if (ContainsAny(N, {TEXT("orm"), TEXT("metallicroughness"), TEXT("arm"), TEXT("packed"), TEXT("mask")}))
		{
			return ESlotRole::Orm;
		}
		if (N.Contains(TEXT("rough"), ESearchCase::CaseSensitive))
		{
			return ESlotRole::Rough;
		}
		if (ContainsAny(N, {TEXT("height"), TEXT("displacement"), TEXT("disp")}))
		{
			return ESlotRole::Height;
		}
		if (ContainsAny(N, {TEXT("basecolor"), TEXT("albedo"), TEXT("diffuse"), TEXT("color"), TEXT("colour")}))
		{
			return ESlotRole::Colour;
		}
		return ESlotRole::None;
	}

	/** A texture's role from its settings, for a parameter whose name says nothing: normal-map compression, sRGB, Masks. */
	static ESlotRole RoleBySettings(const UTexture2D* Tex)
	{
		if (Tex->CompressionSettings == TC_Normalmap)
		{
			return ESlotRole::Normal;
		}
		if (Tex->SRGB)
		{
			return ESlotRole::Colour;
		}
		return Tex->CompressionSettings == TC_Masks ? ESlotRole::Orm : ESlotRole::None;
	}

	/**
	 * The layer's textures from a slot material instead of the push: the texture parameters of the material instance
	 * and its parents (the values it renders with), classified by name, else by texture settings. Of several for one
	 * role, a name match wins over a settings match, then the shortest name, then the first by name. A roughness map
	 * wins over an ORM map. The source texture assets are referenced as they are: nothing is copied or changed. False
	 * (the layer keeps the push's textures) when the material has no colour texture.
	 */
	static bool TakeSlotTextures(FMatLayer& L, UMaterialInterface* Slot)
	{
		TArray<FMaterialParameterInfo> Infos;
		TArray<FGuid> Ids;
		Slot->GetAllTextureParameterInfo(Infos, Ids);
		struct FCandidate
		{
			ESlotRole Role;
			int32 Rank;
			FString Key;
			UTexture2D* Tex;
		};
		TArray<FCandidate> Found;
		for (const FMaterialParameterInfo& Info : Infos)
		{
			if (Info.Association != GlobalParameter)
			{
				continue;
			}
			UTexture* Value = nullptr;
			UTexture2D* Tex = Slot->GetTextureParameterValue(FHashedMaterialParameterInfo(Info), Value) ? Cast<UTexture2D>(Value) : nullptr;
			if (!Tex)
			{
				continue;
			}
			const FString Name = Info.Name.ToString();
			ESlotRole Role = RoleByName(Name);
			int32 Rank = 0;
			if (Role == ESlotRole::None)
			{
				Role = RoleBySettings(Tex);
				Rank = 1;
			}
			if (Role != ESlotRole::None)
			{
				Found.Add({Role, Rank, Squash(Name), Tex});
			}
		}
		Found.Sort([](const FCandidate& A, const FCandidate& B)
		{
			if (A.Rank != B.Rank)
			{
				return A.Rank < B.Rank;
			}
			return A.Key.Len() != B.Key.Len() ? A.Key.Len() < B.Key.Len() : A.Key < B.Key;
		});
		auto Pick = [&Found](ESlotRole Role) -> UTexture2D*
		{
			const FCandidate* C = Found.FindByPredicate([Role](const FCandidate& X) { return X.Role == Role; });
			return C ? C->Tex : nullptr;
		};
		UTexture2D* Colour = Pick(ESlotRole::Colour);
		if (!Colour)
		{
			return false;
		}
		UTexture2D* Rough = Pick(ESlotRole::Rough);
		L.RoughChannel = TEXT("r");
		if (!Rough)
		{
			Rough = Pick(ESlotRole::Orm);
			if (Rough)
			{
				L.RoughChannel = TEXT("g");
			}
		}
		UTexture2D* const Got[NumRoles] = {Colour, Pick(ESlotRole::Normal), Rough, Pick(ESlotRole::Height)};
		for (int32 R = 0; R < NumRoles; ++R)
		{
			L.bHas[R] = Got[R] != nullptr;
			L.Texture[R] = Got[R];
			L.Sampler[R] = Got[R] ? MaterialExpressionUtils::GetSamplerTypeForTexture(Got[R]) : RoleSampler[R];
			L.File[R].Reset();
			L.Asset[R].Reset();
		}
		L.SlotPath = PackagePathOf(Slot);
		return true;
	}

	/** Height centres computed in this editor session, by texture path, source id and role. */
	static TMap<FString, double>& CentreCache()
	{
		static TMap<FString, double> Cache;
		return Cache;
	}

	/** The mean linear luminance (a colour map) or red (a height map) of a texture's source image; false without one. */
	static bool SourceMean(UTexture2D* Tex, bool bLuminance, const FString& Key, double& Out)
	{
		if (const double* Have = CentreCache().Find(Key))
		{
			Out = *Have;
			return true;
		}
		FImage Image;
		if (!Tex->Source.IsValid() || !Tex->Source.GetMipImage(Image, 0))
		{
			return false;
		}
		// Converted to linear from the source's own gamma (sRGB for a colour map).
		const FLinearColor Mean = FImageCore::ComputeImageLinearAverage(Image);
		const double V = bLuminance ? LumWeights[0] * Mean.R + LumWeights[1] * Mean.G + LumWeights[2] * Mean.B : Mean.R;
		Out = FMath::Clamp(V, 0.0, 1.0);
		CentreCache().Add(Key, Out);
		return true;
	}

	/**
	 * "<L> Height Centre" of each height-blend layer, set every push (not a student value): the mean of the texture its
	 * height blend reads, the height map or else the colour map's luminance; 0.5 without either. Computed once per
	 * texture source and kept on the instance as "TirHeightCentre.<L>" = "<texture>|<source id>|<role>|<value>", so a
	 * Fab texture is never modified to cache it.
	 */
	static void SetHeightCentres(UMaterialInstanceConstant* Mi, FMatSpec& Spec, FRunLog& Log)
	{
		for (FMatLayer& L : Spec.Layers)
		{
			if (!L.IsHeight())
			{
				continue;
			}
			const int32 Role = L.Uses(HeightRole) ? HeightRole : (L.bHas[0] ? 0 : INDEX_NONE);
			L.HeightCentre = 0.5;
			if (Role != INDEX_NONE && L.Texture[Role])
			{
				UTexture2D* Tex = L.Texture[Role];
				const FString Key = FString::Printf(TEXT("%s|%s|%s"), *Tex->GetPathName(), *Tex->Source.GetId().ToString(), RoleNames[Role]);
				const FName Tag(*FString::Printf(TEXT("%s.%s"), CentreTag, *L.Name));
				const FString Cached = UEditorAssetLibrary::GetMetadataTag(Mi, Tag);
				FString CachedKey, CachedValue;
				if (Cached.Split(TEXT("|"), &CachedKey, &CachedValue, ESearchCase::CaseSensitive, ESearchDir::FromEnd) && CachedKey == Key
					&& FCString::IsNumeric(*CachedValue))
				{
					L.HeightCentre = FMath::Clamp(FCString::Atod(*CachedValue), 0.0, 1.0);
				}
				else if (SourceMean(Tex, Role == 0, Key, L.HeightCentre))
				{
					UEditorAssetLibrary::SetMetadataTag(Mi, Tag, Key + TEXT("|") + JsonNumber(L.HeightCentre));
					Log.Add(FString::Printf(TEXT("%s Height Centre = %s (mean of %s)"), *L.Name, *PyG(L.HeightCentre), *Tex->GetName()));
				}
				else
				{
					Log.Add(FString::Printf(TEXT("WARNING: %s has no source image, so %s Height Centre is 0.5"), *Tex->GetName(), *L.Name));
				}
			}
			UMaterialEditingLibrary::SetMaterialInstanceScalarParameterValue(Mi, FName(*(L.Name + TEXT(" Height Centre"))),
				static_cast<float>(L.HeightCentre));
		}
	}

	/**
	 * Layers whose slot in the set-up (the landscape's own, else the project's) holds a checked material take their
	 * textures from it. A guessed or empty slot, or a material without a colour texture, keeps the push's textures.
	 */
	static void ApplySlots(const ALandscape* Land, FMatSpec& Spec, TArray<FString>& Warnings, FRunLog& Log)
	{
		for (FMatLayer& L : Spec.Layers)
		{
			const FTirMaterialSlot Slot = UTirSetup::ResolveMaterial(Land, L.Name);
			if (!Slot.IsSet() || Slot.bGuess)
			{
				continue;
			}
			UMaterialInterface* Mat = Slot.Material.LoadSynchronous();
			if (!Mat)
			{
				Warnings.Add(FString::Printf(TEXT("the %s material %s could not be loaded; %s uses Tir's textures"), *L.Name,
					*Slot.Material.ToString(), *L.Name));
			}
			else if (!TakeSlotTextures(L, Mat))
			{
				Warnings.Add(FString::Printf(TEXT("the %s material %s has no colour texture; %s uses Tir's textures"), *L.Name,
					*Mat->GetName(), *L.Name));
			}
			else
			{
				Log.Add(FString::Printf(TEXT("%s takes its textures from %s"), *L.Name, *L.SlotPath));
			}
		}
	}

	/**
	 * Build (or reuse) the textured base material for this structure and the landscape's instance of it, with
	 * textures always set and the student's tweaks kept (tir_import.ensure_landscape_material). `bReapply` (Apply to
	 * level): the push folder may be pruned, so a texture whose file is gone is taken from its asset imported earlier
	 * (/Game/Tir/Materials/Textures/T_<stem>_<role>), and a slot layer needs neither.
	 */
	static UMaterialInstanceConstant* EnsureLandscapeMaterial(ALandscape* Land, const TSharedPtr<FJsonValue>& Raw, const FString& Folder,
		bool bSave, bool bReapply, TArray<FString>& OutNames, TArray<FString>& OutWarnings, FRunLog& Log, FString& Error)
	{
		FMatSpec Spec;
		if (!ParseMaterial(Raw, Folder, Spec, Error, !bReapply))
		{
			return nullptr;
		}
		UTirSetup::EnsureProject(bSave, Log);
		TArray<FString> SlotWarnings;
		ApplySlots(Land, Spec, SlotWarnings, Log);
		for (FMatLayer& L : Spec.Layers)
		{
			// A slot layer's textures are the slot's own assets: the push's files for it are not imported.
			for (int32 R = 0; R < NumRoles && L.SlotPath.IsEmpty(); ++R)
			{
				if (L.bHas[R])
				{
					if (bReapply && !IFileManager::Get().FileExists(*L.File[R])
						&& !UEditorAssetLibrary::DoesAssetExist(FString::Printf(TEXT("%s/%s"), TexDir, *L.Asset[R])))
					{
						Error = FString::Printf(TEXT("%s %s: %s is gone from the push folder and %s/%s was never imported"), *L.Name, RoleNames[R],
							*FPaths::GetCleanFilename(L.File[R]), TexDir, *L.Asset[R]);
						return nullptr;
					}
					L.Texture[R] = ImportMaterialTexture(L.File[R], L.Asset[R], R, Spec.NormalConvention, bSave, Log, Error);
					if (!L.Texture[R])
					{
						return nullptr;
					}
				}
			}
		}
		FinishCompiling();
		UMaterialInterface* Base = EnsureBaseMaterial(FString::Printf(TEXT("%s/M_TirLandscape_%s"), MatDir, *MaterialSig(Spec)), Spec, bSave, Log, Error);
		if (!Base)
		{
			return nullptr;
		}
		const FString Name = InstanceName(Land);
		const FString MiPath = FString::Printf(TEXT("%s/%s"), MatDir, *Name);
		UObject* MiObj = nullptr;
		if (UEditorAssetLibrary::DoesAssetExist(MiPath))
		{
			MiObj = UEditorAssetLibrary::LoadAsset(MiPath);
		}
		else if (AdoptOldInstance(Land, MiPath, Log))
		{
			MiObj = UEditorAssetLibrary::LoadAsset(MiPath);
		}
		else
		{
			MiObj = FAssetToolsModule::GetModule().Get().CreateAsset(Name, MatDir, UMaterialInstanceConstant::StaticClass(),
				NewObject<UMaterialInstanceConstantFactoryNew>());
			if (MiObj)
			{
				Log.Add(FString::Printf(TEXT("created material instance %s"), *MiPath));
			}
		}
		UMaterialInstanceConstant* Mi = Cast<UMaterialInstanceConstant>(MiObj);
		if (!Mi)
		{
			Error = MiObj ? FString::Printf(TEXT("%s is not a material instance"), *MiPath) : FString::Printf(TEXT("could not create %s"), *MiPath);
			return nullptr;
		}
		if (Mi->Parent != Base)
		{
			UMaterialEditingLibrary::SetMaterialInstanceParent(Mi, Base);
			Log.Add(FString::Printf(TEXT("%s now uses %s"), *Name, *Base->GetName()));
		}
		for (const FMatLayer& L : Spec.Layers)
		{
			for (int32 R = 0; R < NumRoles; ++R)
			{
				if (L.Uses(R))
				{
					UMaterialEditingLibrary::SetMaterialInstanceTextureParameterValue(Mi, FName(*FString::Printf(TEXT("%s %s"), *L.Name, RoleParam[R])),
						L.Texture[R]);
				}
			}
			if (L.bHas[2])
			{
				// Which channel of the roughness map is roughness: the push's say, or the slot texture's kind. Not a
				// student value.
				UMaterialEditingLibrary::SetMaterialInstanceVectorParameterValue(Mi, FName(*(L.Name + TEXT(" Roughness Channel"))),
					L.RoughChannel == TEXT("g") ? FLinearColor(0.0f, 1.0f, 0.0f, 0.0f) : FLinearColor(1.0f, 0.0f, 0.0f, 0.0f));
			}
		}
		SetHeightCentres(Mi, Spec, Log);
		for (const FMatLayer& L : Spec.Layers)
		{
			if (!L.bHas[0])
			{
				UMaterialEditingLibrary::SetMaterialInstanceVectorParameterValue(Mi, FName(*(L.Name + TEXT(" Colour"))), Linear(L.Fallback, 1.0));
			}
		}
		const FVector S = Land->GetActorScale3D();
		UMaterialEditingLibrary::SetMaterialInstanceVectorParameterValue(Mi, FName(QuadParam),
			FLinearColor(static_cast<float>(S.X / 100.0), static_cast<float>(S.Y / 100.0), 0.0f, 0.0f));
		OutWarnings = SetStudentParams(Mi, Spec);
		OutWarnings.Append(SlotWarnings);
		{
			TSharedRef<FJsonObject> Last = MakeShared<FJsonObject>();
			Last->SetStringField(TEXT("folder"), Folder);
			Last->SetField(TEXT("material"), Raw);
			FString Text;
			const TSharedRef<TJsonWriter<TCHAR, TCondensedJsonPrintPolicy<TCHAR>>> Writer = TJsonWriterFactory<TCHAR, TCondensedJsonPrintPolicy<TCHAR>>::Create(&Text);
			FJsonSerializer::Serialize(Last, Writer);
			UEditorAssetLibrary::SetMetadataTag(Mi, FName(LastPushTag), Text);
		}
		UMaterialEditingLibrary::UpdateMaterialInstance(Mi);
		SaveTirAsset(Mi, bSave, Log);
		OutNames.Reset();
		for (const FMatLayer& L : Spec.Layers)
		{
			OutNames.Add(L.Name);
		}
		return Mi;
	}

	// ------------------------------------------------------------------------------------------- public entry

	UMaterialInterface* EnsureSimpleMaterial(bool bSaveAssets, FRunLog& Log)
	{
		if (UEditorAssetLibrary::DoesAssetExist(MaterialPath))
		{
			return Cast<UMaterialInterface>(UEditorAssetLibrary::LoadAsset(MaterialPath));
		}
		FString Folder, Name;
		FString(MaterialPath).Split(TEXT("/"), &Folder, &Name, ESearchCase::CaseSensitive, ESearchDir::FromEnd);
		UMaterial* Mat = Cast<UMaterial>(FAssetToolsModule::GetModule().Get().CreateAsset(Name, Folder, UMaterial::StaticClass(),
			NewObject<UMaterialFactoryNew>()));
		if (!Mat)
		{
			Log.Add(FString::Printf(TEXT("STEP FAILED: simple material: could not create %s"), MaterialPath));
			return nullptr;
		}
		UMaterialExpressionLandscapeLayerBlend* Blend = Cast<UMaterialExpressionLandscapeLayerBlend>(
			UMaterialEditingLibrary::CreateMaterialExpression(Mat, UMaterialExpressionLandscapeLayerBlend::StaticClass(), -300, 0));
		if (Blend)
		{
			TArray<FLayerBlendInput> Inputs;
			for (const FLayerColour& C : LayerColours)
			{
				FLayerBlendInput In;
				In.LayerName = FName(C.Name);
				In.BlendType = LB_WeightBlend;
				Inputs.Add(In);
			}
			Blend->Layers = Inputs;
			Blend->PostEditChange();
		}
		for (int32 I = 0; I < static_cast<int32>(UE_ARRAY_COUNT(LayerColours)); ++I)
		{
			UMaterialExpressionVectorParameter* P = Cast<UMaterialExpressionVectorParameter>(
				UMaterialEditingLibrary::CreateMaterialExpression(Mat, UMaterialExpressionVectorParameter::StaticClass(), -700, I * 160));
			if (!P)
			{
				continue;
			}
			P->ParameterName = FName(*FString::Printf(TEXT("%s colour"), LayerColours[I].Name));
			P->DefaultValue = Linear(LayerColours[I].Rgb, 1.0);
			if (Blend)
			{
				UMaterialEditingLibrary::ConnectMaterialExpressions(P, FString(), Blend, FString(TEXT("Layer ")) + LayerColours[I].Name);
			}
		}
		if (Blend)
		{
			UMaterialEditingLibrary::ConnectMaterialProperty(Blend, FString(), MP_BaseColor);
		}
		UMaterialExpressionConstant* Rough = Cast<UMaterialExpressionConstant>(
			UMaterialEditingLibrary::CreateMaterialExpression(Mat, UMaterialExpressionConstant::StaticClass(), -300, 300));
		if (Rough)
		{
			Rough->R = 0.9f;
			UMaterialEditingLibrary::ConnectMaterialProperty(Rough, FString(), MP_Roughness);
		}
		UMaterialEditingLibrary::RecompileMaterial(Mat);
		SaveTirAsset(Mat, bSaveAssets, Log);
		Log.Add(FString::Printf(TEXT("created material %s"), MaterialPath));
		return Mat;
	}

	UMaterialInterface* ChooseLandscapeMaterial(ALandscape* Land, const TSharedPtr<FJsonObject>& Ue, const TArray<FPushLayer>& Layers,
		const FString& PushFolder, bool bSaveAssets, TArray<FString>& OutWarnings, FRunLog& Log)
	{
		UMaterialInterface* Current = Land->LandscapeMaterial;
		const TSharedPtr<FJsonValue> Raw = Ue.IsValid() ? Field(Ue, TEXT("material")) : nullptr;
		const bool bTir = Current && Current->GetPathName().StartsWith(TirRoot, ESearchCase::CaseSensitive);
		if (Current && !bTir)
		{
			TArray<FString> Names;
			for (const FPushLayer& L : Layers)
			{
				if (L.bWeightBlend)
				{
					Names.Add(L.Name);
				}
			}
			if (Raw.IsValid())
			{
				FMatSpec Spec;
				FString Error;
				if (ParseMaterial(Raw, PushFolder, Spec, Error))
				{
					Names.Reset();
					for (const FMatLayer& L : Spec.Layers)
					{
						Names.Add(L.Name);
					}
				}
				else
				{
					Log.Add(FString::Printf(TEXT("STEP FAILED: material layer names: %s"), *Error));
				}
			}
			OutWarnings.Add(FString::Printf(TEXT("kept your landscape material %s; for the layers to show, it needs a Landscape Layer "
				"Blend with layers named %s"), *Current->GetName(), *FString::Join(Names, TEXT(", "))));
			return Current;
		}
		if (!Raw.IsValid())
		{
			if (!Current || PackagePathOf(Current) == MaterialPath)
			{
				return EnsureSimpleMaterial(bSaveAssets, Log);
			}
			// A Tír material from an earlier push that had one. This push has none (the student stopped using it in
			// Tír), so its layers are the surface colours, which only the simple material shows.
			UMaterialInterface* Simple = EnsureSimpleMaterial(bSaveAssets, Log);
			OutWarnings.Add(FString::Printf(TEXT("switched back to Tir's simple material: this push has no landscape material "
				"(%s is kept in %s)"), *Current->GetName(), MatDir));
			return Simple;
		}
		TArray<FString> Names;
		TArray<FString> Warnings;
		FString Error;
		UMaterialInstanceConstant* Mi = EnsureLandscapeMaterial(Land, Raw, PushFolder, bSaveAssets, false, Names, Warnings, Log, Error);
		if (!Mi)
		{
			Log.Add(FString::Printf(TEXT("STEP FAILED: landscape material: %s"), *Error));
			UMaterialInterface* Simple = EnsureSimpleMaterial(bSaveAssets, Log);
			OutWarnings.Add(FString::Printf(TEXT("the textured material was not built (%s); using the simple colour material"), *Error));
			return Simple;
		}
		TSet<FString> Painted;
		for (const FPushLayer& L : Layers)
		{
			Painted.Add(L.Name);
		}
		TArray<FString> Missing;
		for (const FString& N : Names)
		{
			if (!Painted.Contains(N))
			{
				Missing.Add(N);
			}
		}
		if (!Missing.IsEmpty())
		{
			Warnings.Add(FString::Printf(TEXT("material layers %s have no paint layer in this push, so they will not show"),
				*FString::Join(Missing, TEXT(", "))));
		}
		OutWarnings.Append(Warnings);
		return Mi;
	}

	bool ReapplyLandscapeMaterial(ALandscape* Land, bool bSaveAssets, TArray<FString>& OutWarnings, FRunLog& Log, FString& OutError)
	{
		UMaterialInstanceConstant* Mi = Land ? Cast<UMaterialInstanceConstant>(Land->LandscapeMaterial) : nullptr;
		if (!Mi || !Mi->GetPathName().StartsWith(FString(MatDir) + TEXT("/"), ESearchCase::CaseSensitive))
		{
			OutError = Land ? FString::Printf(TEXT("%s does not carry Tir's textured material; push from Tir once"), *Land->GetActorLabel())
							: FString(TEXT("there is no landscape"));
			return false;
		}
		const FString Text = UEditorAssetLibrary::GetMetadataTag(Mi, FName(LastPushTag));
		TSharedPtr<FJsonValue> Value;
		const TSharedRef<TJsonReader<>> Reader = TJsonReaderFactory<>::Create(Text);
		// Numbers keep their text, as the push's sidecar was read.
		if (Text.IsEmpty() || !FJsonSerializer::Deserialize(Reader, Value, FJsonSerializer::EFlags::StoreNumbersAsStrings) || !Value.IsValid()
			|| Value->Type != EJson::Object)
		{
			OutError = FString::Printf(TEXT("no push is recorded on %s; push from Tir once"), *Mi->GetName());
			return false;
		}
		const TSharedPtr<FJsonObject> Last = Value->AsObject();
		FString Folder;
		const TSharedPtr<FJsonValue> Raw = Field(Last, TEXT("material"));
		if (!Last->TryGetStringField(TEXT("folder"), Folder) || !Raw.IsValid())
		{
			OutError = FString::Printf(TEXT("the push recorded on %s is incomplete; push from Tir again"), *Mi->GetName());
			return false;
		}
		TArray<FString> Names;
		FString Error;
		UMaterialInstanceConstant* Built = EnsureLandscapeMaterial(Land, Raw, Folder, bSaveAssets, true, Names, OutWarnings, Log, Error);
		if (!Built)
		{
			OutError = FString::Printf(TEXT("the material was not rebuilt (%s); push from Tir again"), *Error);
			return false;
		}
		Land->Modify();
		Land->LandscapeMaterial = Built;
		FPropertyChangedEvent MaterialChanged(FindFieldChecked<FProperty>(ALandscapeProxy::StaticClass(), TEXT("LandscapeMaterial")));
		Land->PostEditChangeProperty(MaterialChanged);
		Log.Add(FString::Printf(TEXT("applied the set-up to %s's material %s (layers %s)"), *Land->GetActorLabel(), *Built->GetName(),
			*FString::Join(Names, TEXT(", "))));
		return true;
	}
}
