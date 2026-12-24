// Just enough of OpenCASCADE's names for libslic3r/Format/STEP.hpp to parse. STEP import is not built.
#pragma once
#include <string>
#define Handle(T) T*
struct TopoDS_Shape {};
struct Message_ProgressScope {};
struct Message_ProgressIndicator {
    virtual ~Message_ProgressIndicator() = default;
    virtual bool UserBreak() { return false; }
    virtual void Show(const Message_ProgressScope &, const bool) {}
    double GetPosition() const { return 0; }
};
struct XCAFApp_Application { static XCAFApp_Application *GetApplication() { return nullptr; } };
struct TDocStd_Document {};
struct XCAFDoc_ShapeTool {};
