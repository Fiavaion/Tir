// SPDX-License-Identifier: MIT OR Apache-2.0
// Copyright (c) Tír contributors.
//
// Port of tir_import.py's drawn-path code (SPLINE_TAG .. apply_splines). The T3D text, names, tags, labels and
// meshes are the same, so splines made by the plugin and by the Python bridge replace each other. Python
// exceptions become bool results and error strings.
#include "TirSplines.h"

#include <cmath>

#include "AssetImportTask.h"
#include "AssetToolsModule.h"
#include "Components/SplineMeshComponent.h"
#include "Editor.h"
#include "EditorAssetLibrary.h"
#include "EngineUtils.h"
#include "Engine/StaticMesh.h"
#include "Factories/LevelFactory.h"
#include "HAL/FileManager.h"
#include "HAL/PlatformMisc.h"
#include "IAssetTools.h"
#include "Landscape.h"
#include "LandscapeSplineActor.h"
#include "LandscapeSplineControlPoint.h"
#include "LandscapeSplineSegment.h"
#include "LandscapeSplinesComponent.h"
#include "Misc/DateTime.h"
#include "Misc/FileHelper.h"
#include "Misc/Paths.h"
#include "Subsystems/EditorActorSubsystem.h"
#include "TirBridgeProtocol.h"
#include "TirEditorUtil.h"
#include "UObject/Package.h"
#include "UObject/StrongObjectPtr.h"
#include "UObject/UnrealType.h"

namespace TirBridge
{
	static const TCHAR* SplineTag = TEXT("TirPath");
	// Only an actor whose tag matches its own name is Tir's to replace (a copy the student made has a new name).
	static const TCHAR* OwnerTag = TEXT("TirPathActor:");
	static const TCHAR* RoadMesh = TEXT("/Engine/BasicShapes/Plane");
	static constexpr double SplineMeshLiftCm = 30.0;
	static constexpr double RoadMeshFlatten = 0.01;
	static constexpr int32 MaxPaths = 256;
	static constexpr int32 MaxTotalPoints = 20000;
	static constexpr double MaxCoordM = 1.0e7;
	static constexpr int32 MaxNameChars = 64;

	// Import tasks stay alive until the editor quits: a freed task's element handle crashed the editor at frame end.
	static TArray<TStrongObjectPtr<UAssetImportTask>>& KeptTasks()
	{
		static TArray<TStrongObjectPtr<UAssetImportTask>> Tasks;
		return Tasks;
	}
	static int32 SplineImports = 0;

	struct FSplinePoint
	{
		double PosM[2] = {0, 0};
		double ZM = 0;
		double WidthM = 0;
		double Dir[3] = {0, 0, 0};
	};

	struct FSplinePath
	{
		FString Id;
		FString Name;
		FString T3dName;
		double FalloffM = 0;
		TArray<FSplinePoint> Points;
	};

	// ------------------------------------------------------------------------------------------- text

	static TArray<uint32> ToCodePoints(const FString& S)
	{
		TArray<uint32> Out;
		const int32 N = S.Len();
		for (int32 I = 0; I < N; ++I)
		{
			const uint32 C = static_cast<uint32>(S[I]);
			if (C >= 0xD800 && C <= 0xDBFF && I + 1 < N)
			{
				const uint32 L = static_cast<uint32>(S[I + 1]);
				if (L >= 0xDC00 && L <= 0xDFFF)
				{
					Out.Add(0x10000 + ((C - 0xD800) << 10) + (L - 0xDC00));
					++I;
					continue;
				}
			}
			Out.Add(C);
		}
		return Out;
	}

	static FString FromCodePoints(const TArray<uint32>& Points)
	{
		FString Out;
		for (const uint32 C : Points)
		{
			if (C >= 0x10000)
			{
				const uint32 V = C - 0x10000;
				Out.AppendChar(static_cast<TCHAR>(0xD800 + (V >> 10)));
				Out.AppendChar(static_cast<TCHAR>(0xDC00 + (V & 0x3FF)));
			}
			else
			{
				Out.AppendChar(static_cast<TCHAR>(C));
			}
		}
		return Out;
	}

	/** Unicode category C* (control, format, surrogate, private use) for the characters a name can realistically hold. */
	static bool IsOtherCategory(uint32 C)
	{
		return C < 0x20 || (C >= 0x7F && C <= 0x9F) || C == 0xAD || (C >= 0x600 && C <= 0x605) || C == 0x61C || C == 0x6DD
			|| C == 0x70F || C == 0x180E || (C >= 0x200B && C <= 0x200F) || (C >= 0x202A && C <= 0x202E)
			|| (C >= 0x2060 && C <= 0x2064) || (C >= 0x2066 && C <= 0x206F) || (C >= 0xD800 && C <= 0xDFFF)
			|| (C >= 0xE000 && C <= 0xF8FF) || C == 0xFEFF || (C >= 0xFFF9 && C <= 0xFFFB) || C == 0xFFFE || C == 0xFFFF
			|| C == 0xE0001 || (C >= 0xE0020 && C <= 0xE007F) || C >= 0xF0000;
	}

	/**
	 * What Python's unicodedata.normalize("NFKD", ...).encode("ascii", "ignore") keeps of one character: Latin-1
	 * and Latin Extended-A letters lose their accents, ligatures and fullwidth forms become ASCII, combining marks
	 * and letters with no decomposition (AE, O-slash, sharp s, eth, thorn, stroke letters) vanish.
	 */
	static void AppendAsciiOfNfkd(uint32 C, FString& Out)
	{
		if (C < 0x80)
		{
			Out.AppendChar(static_cast<TCHAR>(C));
			return;
		}
		// '.' marks "no ASCII left".
		static const TCHAR* Latin1Upper = TEXT("AAAAAA.CEEEEIIII.NOOOOO..UUUUY..");
		static const TCHAR* Latin1Lower = TEXT("aaaaaa.ceeeeiiii.nooooo..uuuuy.y");
		static const TCHAR* LatinExtA = TEXT("AaAaAaCcCcCcCcDd..EeEeEeEeEeGgGgGgGgHh..IiIiIiIiI.IiJjKk.LlLlLlLl..NnNnNnn..OoOoOo..RrRrRrSsSsSsSsTtTt..UuUuUuUuUuUuWwYyYZzZzZzs");
		TCHAR Mapped = '.';
		if (C >= 0xC0 && C <= 0xDF)
		{
			Mapped = Latin1Upper[C - 0xC0];
		}
		else if (C >= 0xE0 && C <= 0xFF)
		{
			Mapped = Latin1Lower[C - 0xE0];
		}
		else if (C == 0x132 || C == 0x133)
		{
			Out += (C == 0x132) ? TEXT("IJ") : TEXT("ij");
			return;
		}
		else if (C >= 0x100 && C <= 0x17F)
		{
			Mapped = LatinExtA[C - 0x100];
		}
		else if (C == 0xB2 || C == 0xB3)
		{
			Mapped = (C == 0xB2) ? '2' : '3';
		}
		else if (C == 0xB9)
		{
			Mapped = '1';
		}
		else if (C == 0xAA)
		{
			Mapped = 'a';
		}
		else if (C == 0xBA)
		{
			Mapped = 'o';
		}
		else if (C >= 0xFF01 && C <= 0xFF5E)
		{
			Mapped = static_cast<TCHAR>(C - 0xFEE0);
		}
		else if (C == 0xFB00 || C == 0xFB01 || C == 0xFB02)
		{
			Out += (C == 0xFB00) ? TEXT("ff") : (C == 0xFB01) ? TEXT("fi") : TEXT("fl");
			return;
		}
		if (Mapped != '.')
		{
			Out.AppendChar(Mapped);
		}
	}

	/** tir_import._name: text, control characters dropped, at most MaxNameChars characters. */
	static FString CleanName(const FString& V)
	{
		TArray<uint32> Kept;
		const TArray<uint32> Points = ToCodePoints(V);
		for (int32 I = 0; I < Points.Num() && I < MaxNameChars; ++I)
		{
			if (!IsOtherCategory(Points[I]))
			{
				Kept.Add(Points[I]);
			}
		}
		FString Out = FromCodePoints(Kept).TrimStartAndEnd();
		return Out.IsEmpty() ? FString(TEXT("Path")) : Out;
	}

	/** tir_import.t3d_text: accents taken off, then ASCII letters, digits, spaces and hyphens only. */
	static FString T3dText(const FString& V)
	{
		FString Plain;
		for (const uint32 C : ToCodePoints(V))
		{
			AppendAsciiOfNfkd(C, Plain);
		}
		FString Out;
		for (const TCHAR C : Plain)
		{
			const bool bAlnum = (C >= '0' && C <= '9') || (C >= 'a' && C <= 'z') || (C >= 'A' && C <= 'Z');
			Out.AppendChar(bAlnum || C == ' ' || C == '-' ? C : TCHAR(' '));
		}
		Out.TrimStartAndEndInline();
		return Out.IsEmpty() ? FString(TEXT("Path")) : Out;
	}

	// ------------------------------------------------------------------------------------------- parsing

	static FString ReprValue(const TSharedPtr<FJsonValue>& V)
	{
		if (!V.IsValid() || V->IsNull())
		{
			return TEXT("None");
		}
		switch (V->Type)
		{
		case EJson::Boolean:
			return V->AsBool() ? TEXT("True") : TEXT("False");
		case EJson::Number:
			return PyRepr(V->AsNumber());
		case EJson::String:
			return TEXT("'") + V->AsString() + TEXT("'");
		case EJson::Array:
			return TEXT("[...]");
		default:
			return TEXT("{...}");
		}
	}

	/** tir_import._number; Lo / Hi are optional (null for none). */
	static bool Number(const TSharedPtr<FJsonValue>& V, const FString& What, const double* Lo, const double* Hi, double& Out,
		FString& Error)
	{
		if (!V.IsValid() || V->Type != EJson::Number || !FMath::IsFinite(V->AsNumber()))
		{
			Error = FString::Printf(TEXT("%s must be a finite number, got %s"), *What, *ReprValue(V));
			return false;
		}
		const double X = V->AsNumber();
		if ((Lo && X < *Lo) || (Hi && X > *Hi))
		{
			Error = FString::Printf(TEXT("%s = %s is out of range"), *What, *PyG(X));
			return false;
		}
		Out = X;
		return true;
	}

	static bool NameOf(const TSharedPtr<FJsonValue>& V, const FString& What, FString& Out, FString& Error)
	{
		if (!V.IsValid() || V->Type != EJson::String)
		{
			Error = FString::Printf(TEXT("%s must be text, got %s"), *What, *ReprValue(V));
			return false;
		}
		Out = CleanName(V->AsString());
		return true;
	}

	static bool ParsePaths(const TSharedPtr<FJsonObject>& Ue, double Scale, TArray<FSplinePath>& Out, FString& Error)
	{
		TSharedPtr<FJsonValue> Raw = Ue.IsValid() ? Ue->TryGetField(TEXT("paths")) : nullptr;
		if (!Raw.IsValid() || Raw->IsNull())
		{
			return true;
		}
		if (Raw->Type != EJson::Array || Raw->AsArray().Num() > MaxPaths)
		{
			Error = FString::Printf(TEXT("paths must be a list of at most %d paths"), MaxPaths);
			return false;
		}
		const double ScaleLo = MinScale, ScaleHi = MaxScale;
		double S = 1.0;
		{
			const TSharedPtr<FJsonValue> ScaleValue = MakeShared<FJsonValueNumber>(Scale);
			if (!Number(ScaleValue, TEXT("scale"), &ScaleLo, &ScaleHi, S, Error))
			{
				return false;
			}
		}
		const double CoordLo = -MaxCoordM, CoordHi = MaxCoordM, Zero = 0.0, BigSize = 1.0e5, DirLo = -1.0001, DirHi = 1.0001;
		int32 Total = 0;
		const TArray<TSharedPtr<FJsonValue>>& Paths = Raw->AsArray();
		for (int32 I = 0; I < Paths.Num(); ++I)
		{
			const FString What = FString::Printf(TEXT("path %d"), I);
			if (!Paths[I].IsValid() || Paths[I]->Type != EJson::Object)
			{
				Error = What + TEXT(" must be an object");
				return false;
			}
			const TSharedPtr<FJsonObject> P = Paths[I]->AsObject();
			const TSharedPtr<FJsonValue> Pts = P->TryGetField(TEXT("points"));
			if (!Pts.IsValid() || Pts->Type != EJson::Array || Pts->AsArray().Num() < 2)
			{
				Error = What + TEXT(" needs at least 2 points");
				return false;
			}
			const TArray<TSharedPtr<FJsonValue>>& PtArr = Pts->AsArray();
			Total += PtArr.Num();
			if (Total > MaxTotalPoints)
			{
				Error = FString::Printf(TEXT("more than %d control points in all"), MaxTotalPoints);
				return false;
			}
			FSplinePath Path;
			for (int32 K = 0; K < PtArr.Num(); ++K)
			{
				const FString W = FString::Printf(TEXT("%s point %d"), *What, K);
				if (!PtArr[K].IsValid() || PtArr[K]->Type != EJson::Object)
				{
					Error = W + TEXT(" must be an object");
					return false;
				}
				const TSharedPtr<FJsonObject> Q = PtArr[K]->AsObject();
				const TSharedPtr<FJsonValue> Pos = Q->TryGetField(TEXT("pos_m"));
				const TSharedPtr<FJsonValue> Dir = Q->TryGetField(TEXT("dir"));
				if (!Pos.IsValid() || Pos->Type != EJson::Array || Pos->AsArray().Num() != 2 || !Dir.IsValid()
					|| Dir->Type != EJson::Array || Dir->AsArray().Num() != 3)
				{
					Error = W + TEXT(" needs pos_m [x, y] and dir [x, y, z]");
					return false;
				}
				FSplinePoint Point;
				double V = 0;
				for (int32 A = 0; A < 2; ++A)
				{
					if (!Number(Pos->AsArray()[A], W + TEXT(" pos_m"), &CoordLo, &CoordHi, V, Error))
					{
						return false;
					}
					Point.PosM[A] = V * S;
				}
				if (!Number(Q->TryGetField(TEXT("z_m")), W + TEXT(" z_m"), &CoordLo, &CoordHi, V, Error))
				{
					return false;
				}
				Point.ZM = V * S;
				if (!Number(Q->TryGetField(TEXT("width_m")), W + TEXT(" width_m"), &Zero, &BigSize, V, Error))
				{
					return false;
				}
				Point.WidthM = V * S;
				for (int32 A = 0; A < 3; ++A)
				{
					if (!Number(Dir->AsArray()[A], W + TEXT(" dir"), &DirLo, &DirHi, V, Error))
					{
						return false;
					}
					Point.Dir[A] = V;
				}
				Path.Points.Add(Point);
			}
			if (!NameOf(P->TryGetField(TEXT("name")), What + TEXT(" name"), Path.Name, Error))
			{
				return false;
			}
			FString IdName;
			if (!NameOf(P->TryGetField(TEXT("id")), What + TEXT(" id"), IdName, Error))
			{
				return false;
			}
			TArray<uint32> IdPoints = ToCodePoints(IdName);
			if (IdPoints.Num() > 32)
			{
				IdPoints.SetNum(32);
			}
			Path.Id = T3dText(FromCodePoints(IdPoints)).Replace(TEXT(" "), TEXT(""));
			Path.T3dName = T3dText(Path.Name);
			double Fall = 0;
			if (!Number(P->TryGetField(TEXT("falloff_m")), What + TEXT(" falloff_m"), &Zero, &BigSize, Fall, Error))
			{
				return false;
			}
			Path.FalloffM = Fall * S;
			Out.Add(MoveTemp(Path));
		}
		return true;
	}

	// ------------------------------------------------------------------------------------------- T3D

	/** A T3D actor's object name: TirS, the time in milliseconds as 7 letters and the session's actor count as 3. */
	static FString SplineActorName()
	{
		auto Letters = [](int64 N, int32 Width)
		{
			FString Out;
			for (int32 K = Width - 1; K >= 0; --K)
			{
				int64 Div = 1;
				for (int32 J = 0; J < K; ++J)
				{
					Div *= 26;
				}
				Out.AppendChar(static_cast<TCHAR>('a' + (N / Div) % 26));
			}
			return Out;
		};
		++SplineImports;
		const int64 Ms = (FDateTime::UtcNow().GetTicks() - FDateTime(1970, 1, 1).GetTicks()) / ETimespan::TicksPerMillisecond;
		return FString::Printf(TEXT("TirS%s%s"), *Letters(Ms, 7), *Letters(SplineImports, 3));
	}

	static FString SplineActorT3d(const FSplinePath& Path, const FVector2D& CornerCm, const FString& LandPath, const FString& Name)
	{
		const int32 Count = Path.Points.Num();
		TArray<FVector> Loc;
		for (const FSplinePoint& Q : Path.Points)
		{
			Loc.Add(FVector(CornerCm.X + Q.PosM[0] * 100.0, CornerCm.Y + Q.PosM[1] * 100.0, Q.ZM * 100.0));
		}
		const double Fall = Path.FalloffM * 100.0;
		const double RadToDeg = 180.0 / UE_DOUBLE_PI;
		FString Decl, Body;
		for (int32 I = 0; I < Count; ++I)
		{
			const FSplinePoint& Q = Path.Points[I];
			const double Yaw = std::atan2(Q.Dir[1], Q.Dir[0]) * RadToDeg;
			const double Pitch = std::atan2(Q.Dir[2], std::hypot(Q.Dir[0], Q.Dir[1])) * RadToDeg;
			TArray<FString> Segs;
			if (I > 0)
			{
				Segs.Add(FString::Printf(TEXT("(Segment=LandscapeSplineSegment'TirSeg_%d',End=True)"), I - 1));
			}
			if (I < Count - 1)
			{
				Segs.Add(FString::Printf(TEXT("(Segment=LandscapeSplineSegment'TirSeg_%d',End=False)"), I));
			}
			Decl += FString::Printf(TEXT("            Begin Object Class=/Script/Landscape.LandscapeSplineControlPoint Name=\"TirCP_%d\"\n")
				TEXT("            End Object\n"), I);
			FString Connected;
			for (int32 K = 0; K < Segs.Num(); ++K)
			{
				Connected += FString::Printf(TEXT("               ConnectedSegments(%d)=%s\n"), K, *Segs[K]);
			}
			Body += FString::Printf(TEXT("            Begin Object Name=\"TirCP_%d\"\n")
				TEXT("               Location=(X=%.2f,Y=%.2f,Z=%.2f)\n")
				TEXT("               Rotation=(Pitch=%.4f,Yaw=%.4f,Roll=0.0)\n")
				TEXT("               Width=%.2f\n")
				TEXT("               SideFalloff=%.2f\n")
				TEXT("               EndFalloff=%.2f\n")
				TEXT("               bRaiseTerrain=False\n")
				TEXT("               bLowerTerrain=False\n")
				TEXT("%s")
				TEXT("            End Object\n"),
				I, Loc[I].X, Loc[I].Y, Loc[I].Z, Pitch, Yaw, Q.WidthM * 50.0, Fall, Fall, *Connected);
		}
		for (int32 I = 0; I < Count - 1; ++I)
		{
			const FVector& A = Loc[I];
			const FVector& B = Loc[I + 1];
			double Sum = 0.0;
			Sum += (B.X - A.X) * (B.X - A.X);
			Sum += (B.Y - A.Y) * (B.Y - A.Y);
			Sum += (B.Z - A.Z) * (B.Z - A.Z);
			const double Len = FMath::Max(std::sqrt(Sum), 1.0);
			Decl += FString::Printf(TEXT("            Begin Object Class=/Script/Landscape.LandscapeSplineSegment Name=\"TirSeg_%d\"\n")
				TEXT("            End Object\n"), I);
			Body += FString::Printf(TEXT("            Begin Object Name=\"TirSeg_%d\"\n")
				TEXT("               Connections(0)=(ControlPoint=LandscapeSplineControlPoint'TirCP_%d',TangentLen=%.2f)\n")
				TEXT("               Connections(1)=(ControlPoint=LandscapeSplineControlPoint'TirCP_%d',TangentLen=%.2f)\n")
				TEXT("               bRaiseTerrain=False\n")
				TEXT("               bLowerTerrain=False\n")
				TEXT("            End Object\n"), I, I, Len, I + 1, -Len);
		}
		FString Arrays;
		for (int32 I = 0; I < Count; ++I)
		{
			Arrays += FString::Printf(TEXT("            ControlPoints(%d)=LandscapeSplineControlPoint'TirCP_%d'\n"), I, I);
		}
		for (int32 I = 0; I < Count - 1; ++I)
		{
			Arrays += FString::Printf(TEXT("            Segments(%d)=LandscapeSplineSegment'TirSeg_%d'\n"), I, I);
		}
		const FString Comp = TEXT("RootComponent0");
		return FString::Printf(TEXT("      Begin Actor Class=/Script/Landscape.LandscapeSplineActor Name=%s\n")
			TEXT("         Begin Object Class=/Script/Landscape.LandscapeSplinesComponent Name=\"%s\"\n%s")
			TEXT("         End Object\n")
			TEXT("         Begin Object Name=\"%s\"\n%s%s")
			TEXT("         End Object\n")
			TEXT("         LandscapeActor=Landscape'%s'\n")
			TEXT("         Tags(0)=\"%s\"\n")
			TEXT("         Tags(1)=\"TirPathId:%s\"\n")
			TEXT("         ActorLabel=\"TirPath %s\"\n")
			TEXT("      End Actor\n"),
			*Name, *Comp, *Decl, *Comp, *Body, *Arrays, *LandPath, SplineTag, *Path.Id, *Path.T3dName);
	}

	static FString SplinesT3d(const TArray<FSplinePath>& Paths, const FVector2D& CornerCm, const FString& LandPath)
	{
		FString Actors;
		for (const FSplinePath& P : Paths)
		{
			Actors += SplineActorT3d(P, CornerCm, LandPath, SplineActorName());
		}
		return FString::Printf(TEXT("Begin Map\n   Begin Level\n%s   End Level\nEnd Map\n"), *Actors);
	}

	// ------------------------------------------------------------------------------------------- actors

	static bool HasTag(const AActor* Actor, const FString& Tag)
	{
		for (const FName& T : Actor->Tags)
		{
			if (T.ToString() == Tag)
			{
				return true;
			}
		}
		return false;
	}

	/** A Landscape Spline actor Tir made and may replace: tagged TirPath and owning its own name. */
	static bool IsTirSpline(const AActor* Actor)
	{
		return Actor && Actor->IsA<ALandscapeSplineActor>() && HasTag(Actor, SplineTag)
			&& HasTag(Actor, FString(OwnerTag) + Actor->GetName());
	}

	static UEditorActorSubsystem* ActorSubsystem()
	{
		return GEditor ? GEditor->GetEditorSubsystem<UEditorActorSubsystem>() : nullptr;
	}

	/** Delete the Landscape Spline actors Tir made. The selection is cleared first, only when there is something to delete. */
	static int32 RemoveTirSplines()
	{
		TArray<AActor*> Mine;
		if (UWorld* World = EditorWorld())
		{
			for (TActorIterator<ALandscapeSplineActor> It(World); It; ++It)
			{
				if (IsTirSpline(*It))
				{
					Mine.Add(*It);
				}
			}
		}
		if (Mine.IsEmpty())
		{
			return 0;
		}
		if (UEditorActorSubsystem* Sub = ActorSubsystem())
		{
			Sub->SelectNothing();
			for (AActor* A : Mine)
			{
				Sub->DestroyActor(A);
			}
		}
		return Mine.Num();
	}

	/** What Python's set_editor_property does around a change: PreEditChange, the change, PostEditChangeProperty. */
	static void EditProperty(UObject* Object, FProperty* Property, TFunctionRef<void()> Change)
	{
		Object->PreEditChange(Property);
		Change();
		FPropertyChangedEvent Event(Property);
		Object->PostEditChangeProperty(Event);
	}

	static ULandscapeSplineControlPoint* FindControlPoint(ULandscapeSplinesComponent* Comp, int32 Index)
	{
		return Cast<ULandscapeSplineControlPoint>(StaticFindObject(ULandscapeSplineControlPoint::StaticClass(), Comp,
			*FString::Printf(TEXT("TirCP_%d"), Index)));
	}

	static ULandscapeSplineSegment* FindSegment(ULandscapeSplinesComponent* Comp, int32 Index)
	{
		return Cast<ULandscapeSplineSegment>(StaticFindObject(ULandscapeSplineSegment::StaticClass(), Comp,
			*FString::Printf(TEXT("TirSeg_%d"), Index)));
	}

	static FLandscapeSplineMeshEntry MeshEntry(UStaticMesh* Mesh)
	{
		FLandscapeSplineMeshEntry Entry;
		Entry.Mesh = Mesh;
		Entry.bScaleToWidth = true;
		Entry.ForwardAxis = ESplineMeshAxis::X;
		Entry.UpAxis = ESplineMeshAxis::Z;
		// The flat plane has no height to show, but its thin collision box does: flatten it (see tir_import.py).
		Entry.Scale = FVector(1.0, 1.0, RoadMeshFlatten);
		return Entry;
	}

	/** Give an imported spline actor its landscape, owner tag and label, rebuild it, and lay `Mesh` along it. */
	static bool FinishSpline(ALandscapeSplineActor* Actor, const FSplinePath& Path, ALandscape* Land, UStaticMesh* Mesh,
		FString& Error)
	{
		FObjectProperty* LandObjectProp = CastField<FObjectProperty>(FindFProperty<FProperty>(Actor->GetClass(), TEXT("LandscapeActor")));
		if (!LandObjectProp)
		{
			Error = TEXT("the spline actor has no LandscapeActor property");
			return false;
		}
		EditProperty(Actor, LandObjectProp, [&]() { LandObjectProp->SetObjectPropertyValue_InContainer(Actor, Land); });
		FProperty* TagsProp = FindFProperty<FProperty>(AActor::StaticClass(), TEXT("Tags"));
		EditProperty(Actor, TagsProp, [&]() { Actor->Tags.Add(FName(*(FString(OwnerTag) + Actor->GetName()))); });
		if (!IsTirSpline(Actor))
		{
			Error = TEXT("could not tag the spline as Tir's");
			return false;
		}
		// An API call, not T3D text: the label carries the name exactly as typed, accents and all.
		Actor->SetActorLabel(TEXT("TirPath ") + Path.Name);
		ULandscapeSplinesComponent* Comp = Actor->FindComponentByClass<ULandscapeSplinesComponent>();
		if (!Comp)
		{
			Error = TEXT("the spline actor has no splines component");
			return false;
		}
		TArray<ULandscapeSplineControlPoint*> Cps;
		while (ULandscapeSplineControlPoint* Cp = FindControlPoint(Comp, Cps.Num()))
		{
			Cps.Add(Cp);
		}
		TArray<ULandscapeSplineSegment*> Segs;
		while (ULandscapeSplineSegment* Sg = FindSegment(Comp, Segs.Num()))
		{
			Segs.Add(Sg);
		}
		if (Cps.Num() != Path.Points.Num())
		{
			Error = FString::Printf(TEXT("%d of %d control points imported"), Cps.Num(), Path.Points.Num());
			return false;
		}
		FProperty* LocationProp = FindFProperty<FProperty>(ULandscapeSplineControlPoint::StaticClass(), TEXT("Location"));
		FProperty* OffsetProp = FindFProperty<FProperty>(ULandscapeSplineControlPoint::StaticClass(), TEXT("SegmentMeshOffset"));
		FProperty* MeshesProp = FindFProperty<FProperty>(ULandscapeSplineSegment::StaticClass(), TEXT("SplineMeshes"));
		FProperty* StreamingProp = FindFProperty<FProperty>(ULandscapeSplineSegment::StaticClass(), TEXT("bPlaceSplineMeshesInStreamingLevels"));
		if (!LocationProp || !OffsetProp || !MeshesProp || !StreamingProp)
		{
			Error = TEXT("a spline property was not found");
			return false;
		}
		// Setting a control point property runs its post-edit change, which rebuilds the spline from the imported data.
		for (ULandscapeSplineControlPoint* Cp : Cps)
		{
			EditProperty(Cp, LocationProp, [&]() { Cp->Location = FVector(Cp->Location); });
			if (Mesh)
			{
				EditProperty(Cp, OffsetProp, [&]() { Cp->SegmentMeshOffset = static_cast<float>(SplineMeshLiftCm); });
			}
		}
		if (Mesh)
		{
			for (ULandscapeSplineSegment* Sg : Segs)
			{
				EditProperty(Sg, StreamingProp, [&]() { Sg->bPlaceSplineMeshesInStreamingLevels = false; });
				EditProperty(Sg, MeshesProp, [&]()
				{
					Sg->SplineMeshes.Reset();
					Sg->SplineMeshes.Add(MeshEntry(Mesh));
				});
			}
		}
		return true;
	}

	/** Import every path as a LandscapeSplineActor on `Land` in one level import. */
	static bool ImportSplines(const TArray<FSplinePath>& Paths, const FVector2D& CornerCm, ALandscape* Land, const FString& Folder,
		TMap<FString, ALandscapeSplineActor*>& OutMade, FString& Error)
	{
		UWorld* World = EditorWorld();
		if (!World)
		{
			Error = TEXT("no editor world");
			return false;
		}
		const FString T3d = FPaths::Combine(Folder, TEXT("tir_splines.t3d"));
		if (!FFileHelper::SaveStringToFile(SplinesT3d(Paths, CornerCm, Land->GetPathName()), *T3d,
			FFileHelper::EEncodingOptions::ForceUTF8WithoutBOM))
		{
			Error = FString::Printf(TEXT("could not write %s"), *T3d);
			return false;
		}
		TSet<FString> Before;
		for (TActorIterator<AActor> It(World); It; ++It)
		{
			Before.Add(It->GetPathName());
		}
		UAssetImportTask* Task = NewObject<UAssetImportTask>();
		Task->Filename = T3d;
		Task->DestinationPath = TEXT("/Game/Tir");
		Task->bAutomated = true;
		Task->bSave = false;
		Task->Factory = NewObject<ULevelFactory>(GetTransientPackage());
		KeptTasks().Add(TStrongObjectPtr<UAssetImportTask>(Task));
		FAssetToolsModule::GetModule().Get().ImportAssetTasks({Task});
		if (UEditorActorSubsystem* Sub = ActorSubsystem())
		{
			Sub->SelectNothing(); // the import selects what it made
		}
		IFileManager::Get().Delete(*T3d, false, true, true);
		for (TActorIterator<ALandscapeSplineActor> It(World); It; ++It)
		{
			if (Before.Contains(It->GetPathName()))
			{
				continue;
			}
			for (const FSplinePath& P : Paths)
			{
				if (HasTag(*It, TEXT("TirPathId:") + P.Id))
				{
					OutMade.Add(P.Id, *It);
				}
			}
		}
		return true;
	}

	/** The mesh to lay along the splines, or null: TIR_SPLINE_MESH, else the road mesh when the push asks for it. */
	static UStaticMesh* SplineMesh(const TSharedPtr<FJsonObject>& Ue, TArray<FString>& Warnings)
	{
		FString Wanted = FPlatformMisc::GetEnvironmentVariable(TEXT("TIR_SPLINE_MESH"));
		if (Wanted.IsEmpty())
		{
			bool bRoad = false;
			if (Ue.IsValid())
			{
				const TSharedPtr<FJsonValue> V = Ue->TryGetField(TEXT("spline_meshes"));
				bRoad = V.IsValid() && V->Type == EJson::Boolean && V->AsBool();
			}
			if (bRoad)
			{
				Wanted = RoadMesh;
			}
		}
		if (Wanted.IsEmpty())
		{
			return nullptr;
		}
		UStaticMesh* Mesh = Cast<UStaticMesh>(UEditorAssetLibrary::LoadAsset(Wanted));
		if (!Mesh)
		{
			Warnings.Add(FString::Printf(TEXT("the road mesh %s is not a static mesh; the splines have no mesh"), *Wanted));
		}
		return Mesh;
	}

	TArray<FString> ApplySplines(ALandscape* Land, const TSharedPtr<FJsonObject>& Ue, double SizeInUnreal, const FString& PushFolder,
		TArray<FString>& OutWarnings, FRunLog& Log)
	{
		TArray<FSplinePath> Paths;
		FString Error;
		if (!ParsePaths(Ue, SizeInUnreal, Paths, Error))
		{
			Log.Add(FString::Printf(TEXT("WARNING: drawn paths left out, the splines from the last push were kept: %s"), *Error));
			OutWarnings.Add(FString::Printf(TEXT("drawn paths were not sent as splines (the splines from the last push were kept): %s"), *Error));
			return {};
		}
		const int32 Gone = RemoveTirSplines();
		if (Gone > 0)
		{
			Log.Add(FString::Printf(TEXT("removed %d Tir spline(s) from the last push"), Gone));
		}
		if (Paths.IsEmpty())
		{
			return {};
		}
		TArray<FString> Warnings;
		UStaticMesh* Mesh = SplineMesh(Ue, Warnings);
		TMap<FString, ALandscapeSplineActor*> Made;
		if (!ImportSplines(Paths, TerrainCorner(Land), Land, PushFolder, Made, Error))
		{
			Log.Add(FString::Printf(TEXT("STEP FAILED: splines import: %s"), *Error));
			Warnings.Add(FString::Printf(TEXT("the drawn paths were not made as splines: %s"), *Error));
			OutWarnings.Append(Warnings);
			return {};
		}
		TArray<FString> Names;
		for (const FSplinePath& P : Paths)
		{
			ALandscapeSplineActor* const* Found = Made.Find(P.Id);
			ALandscapeSplineActor* A = Found ? *Found : nullptr;
			FString Fail;
			if (!A)
			{
				Fail = TEXT("the spline did not import");
			}
			else if (FinishSpline(A, P, Land, Mesh, Fail))
			{
				Names.Add(P.Name);
				continue;
			}
			if (A && !IsTirSpline(A))
			{
				// Untagged, the next push could never replace it.
				if (UEditorActorSubsystem* Sub = ActorSubsystem())
				{
					Sub->DestroyActor(A);
				}
			}
			Log.Add(FString::Printf(TEXT("STEP FAILED: spline %s: %s"), *P.Name, *Fail));
			Warnings.Add(FString::Printf(TEXT("path %s was not made as a spline: %s"), *P.Name, *Fail));
		}
		Log.Add(FString::Printf(TEXT("made %d Landscape Spline(s) as guides (they do not shape the ground): %s"), Names.Num(),
			*FString::Join(Names, TEXT(", "))));
		OutWarnings.Append(Warnings);
		return Names;
	}
}
